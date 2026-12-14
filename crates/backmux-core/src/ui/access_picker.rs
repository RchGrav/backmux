//! The access screen. Before the interface starts its default agent, the
//! person chooses the agent's role (a built-in role or a policy file in
//! `~/.config/backmux/policies/`) and any extra folders it may use. `?` shows
//! what each role can and cannot do.

use std::path::{Path, PathBuf};

use crossterm::event::KeyCode;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::format_ui::sanitize_agent_text;
use crate::acp::policy::{
    list_policy_names, load_policy, named_decision, policy_file_path, policy_wants_local_sandbox,
    PermissionDecision, PolicySpec, ALL_TOOL_KINDS,
};
use crate::acp::policy_builtin::{builtin_role, BUILTIN_POLICY_NAMES};

const MAX_EXTRA_FOLDERS: usize = 32;

/// One role on the screen: a policy name and what it allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleEntry {
    pub name: String,
    pub label: String,
    pub sandboxed: bool,
    pub can: Vec<String>,
    pub cannot: Vec<String>,
}

/// What the screen asks the interface to do after a key.
#[derive(Debug, PartialEq, Eq)]
pub enum AccessAction {
    Stay,
    /// Esc: start no agent; the interface stays idle.
    Cancel,
    /// Enter (or `d` to also persist `default-policy`): start the agent with this policy and folders.
    Start {
        policy: String,
        folders: Vec<String>,
        save_default: bool,
    },
}

pub struct AccessPicker {
    pub agent_id: String,
    agent_label: String,
    cwd: PathBuf,
    roles: Vec<RoleEntry>,
    sel: usize,
    help: bool,
    folders: Vec<String>,
    typing: Option<String>,
    note: Option<String>,
}

/// Describes a policy file: its sandbox and network, and the tool kinds it
/// denies or asks about.
fn describe_spec(name: &str, spec: &PolicySpec) -> RoleEntry {
    let sandboxed = policy_wants_local_sandbox(false, None, spec.sandbox);
    let net = spec.network.as_deref().unwrap_or("default");
    let label = if sandboxed {
        format!("Sandbox · network {net} · custom policy")
    } else {
        "No sandbox · runs as you · custom policy".to_string()
    };
    let mut can = vec![if sandboxed {
        format!("use network policy '{net}'")
    } else {
        "read and change any file you can, run any program".to_string()
    }];
    let mut cannot = Vec::new();
    for kind in ALL_TOOL_KINDS {
        match named_decision(spec, kind, sandboxed) {
            PermissionDecision::Deny => cannot.push(format!("use its {} tools", kind.as_str())),
            PermissionDecision::Ask => cannot.push(format!("use its {} tools without asking you", kind.as_str())),
            PermissionDecision::Allow => {}
        }
    }
    if cannot.is_empty() {
        can.push("work without permission prompts".to_string());
    }
    RoleEntry { name: name.to_string(), label, sandboxed, can, cannot }
}

/// The roles to offer: the built-in roles first, then the person's own
/// policy files. A file named like a built-in role replaces it.
pub fn load_roles(home: &Path) -> Vec<RoleEntry> {
    let mut names: Vec<String> = BUILTIN_POLICY_NAMES.iter().map(|n| n.to_string()).collect();
    for n in list_policy_names(home) {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names.iter().filter_map(|name| load_role(home, name).ok()).collect()
}

pub(super) fn load_role(home: &Path, name: &str) -> Result<RoleEntry, String> {
    let spec = load_policy(home, name)?;
    if let Some(r) = builtin_role(name) {
        if !policy_file_path(home, name)?.is_file() {
            return Ok(RoleEntry {
                name: r.name.to_string(),
                label: r.label.to_string(),
                sandboxed: policy_wants_local_sandbox(false, None, spec.sandbox),
                can: r.can.iter().map(|s| s.to_string()).collect(),
                cannot: r.cannot.iter().map(|s| s.to_string()).collect(),
            });
        }
    }
    Ok(describe_spec(name, &spec))
}

/// Expands `~/` and checks that `raw` names an existing folder.
fn resolve_folder(raw: &str, home: &Path) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Type a folder path.".to_string());
    }
    let path = match raw.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if raw == "~" => home.to_path_buf(),
        None => PathBuf::from(raw),
    };
    let real = path.canonicalize().map_err(|e| format!("{raw}: {e}"))?;
    if !real.is_dir() {
        return Err(format!("{raw} is not a folder."));
    }
    if real == Path::new("/") {
        return Err("Cannot add the root folder '/'.".to_string());
    }
    let home_real = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if real == home_real || home_real.starts_with(&real) {
        return Err("Cannot add your home folder or an ancestor of it.".to_string());
    }
    for sub in [".config/backmux", ".local/state/backmux"] {
        let prot = home_real.join(sub);
        if real.starts_with(&prot) || prot.starts_with(&real) {
            return Err("Cannot add Backmux's config or state folder.".to_string());
        }
    }
    Ok(real.to_string_lossy().into_owned())
}

impl AccessPicker {
    pub fn new(agent_id: &str, agent_label: &str, cwd: &Path, roles: Vec<RoleEntry>, folders: Vec<String>) -> Self {
        Self {
            agent_id: agent_id.to_string(),
            agent_label: agent_label.to_string(),
            cwd: cwd.to_path_buf(),
            roles,
            sel: 0,
            help: false,
            folders,
            typing: None,
            note: None,
        }
    }

    pub fn selected(&self) -> Option<&RoleEntry> {
        self.roles.get(self.sel)
    }

    pub fn editing_folder(&self) -> bool {
        self.typing.is_some()
    }

    pub fn handle_paste(&mut self, text: &str) {
        if let Some(buf) = self.typing.as_mut() {
            for ch in text.chars() {
                if ch != '\r' && ch != '\n' && !ch.is_control() {
                    buf.push(ch);
                }
            }
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, home: &Path) -> AccessAction {
        if let Some(text) = self.typing.as_mut() {
            match code {
                KeyCode::Char(c) => text.push(c),
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Esc => self.typing = None,
                KeyCode::Enter => match resolve_folder(text, home) {
                    Ok(dir) => {
                        if !self.folders.contains(&dir) {
                            if self.folders.len() >= MAX_EXTRA_FOLDERS {
                                self.note = Some(format!("At most {MAX_EXTRA_FOLDERS} folders can be added."));
                                return AccessAction::Stay;
                            }
                            self.folders.push(dir);
                        }
                        self.typing = None;
                        self.note = None;
                    }
                    Err(e) => self.note = Some(e),
                },
                _ => {}
            }
            return AccessAction::Stay;
        }
        self.note = None;
        let sandboxed = self.selected().is_none_or(|r| r.sandboxed);
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.sel = self.sel.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                if self.sel + 1 < self.roles.len() {
                    self.sel += 1;
                }
            }
            KeyCode::Char('?') => self.help = !self.help,
            KeyCode::Char('f') if sandboxed => {
                self.help = false;
                self.typing = Some(String::new());
            }
            KeyCode::Char('x') | KeyCode::Backspace if sandboxed => {
                self.folders.pop();
            }
            KeyCode::Esc => return AccessAction::Cancel,
            KeyCode::Enter | KeyCode::Char('d') => {
                if let Some(role) = self.selected() {
                    let folders = if role.sandboxed { self.folders.clone() } else { Vec::new() };
                    return AccessAction::Start {
                        policy: role.name.clone(),
                        folders,
                        save_default: code == KeyCode::Char('d'),
                    };
                }
            }
            _ => {}
        }
        AccessAction::Stay
    }

    pub(super) fn panel(&self, width: u16) -> super::selection::Selection {
        let rows = self.roles.len();
        super::selection::Selection::single_rows(self.render_lines(width), 1..1 + rows, self.sel, if self.editing_folder() { 1 } else { 2 })
    }

    pub fn render_lines(&self, width: u16) -> Vec<Line<'static>> {
        let w = usize::from(width).max(20);
        let fit = |s: String| -> String { sanitize_agent_text(&s).chars().take(w).collect() };
        let bold = Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD);
        let mut lines = vec![Line::from(Span::styled(fit(format!("Agent access for {}", self.agent_label)), bold))];
        let name_w = self.roles.iter().map(|r| r.name.chars().count()).max().unwrap_or(0);
        for (i, role) in self.roles.iter().enumerate() {
            let marker = if i == self.sel { "▸ " } else { "  " };
            let text = fit(format!("{marker}{:<name_w$}  {}", role.name, role.label));
            let style = if i == self.sel { Style::default().add_modifier(Modifier::BOLD) } else { Style::default() };
            lines.push(Line::from(Span::styled(text, style)));
        }
        if self.selected().is_some_and(|r| !r.sandboxed) {
            lines.push(Line::from(Span::raw(fit(
                "Folders: every folder you can use (this role has no sandbox)".to_string(),
            ))));
        } else {
            // One folder per line; a long path keeps its end, where the folder's name is.
            let cwd = sanitize_agent_text(&self.cwd.display().to_string());
            lines.push(Line::from(Span::raw(fit_tail("Folders: ", &cwd, " (this folder)", w))));
            for f in &self.folders {
                let sf = sanitize_agent_text(f);
                lines.push(Line::from(Span::raw(fit_tail("         ", &sf, " (added)", w))));
            }
        }
        if let Some(text) = &self.typing {
            let clean = sanitize_agent_text(text);
            lines.push(Line::from(Span::raw(fit_tail("Add folder: ", &clean, "▏", w))));
        }
        if let Some(note) = &self.note {
            lines.push(Line::from(Span::styled(fit(note.clone()), Style::default().fg(Color::Yellow))));
        }
        if self.help {
            if let Some(role) = self.selected() {
                lines.push(Line::from(Span::styled(fit(role.name.clone()), bold)));
                for c in &role.can {
                    lines.push(Line::from(Span::raw(fit(format!("  can: {c}")))));
                }
                for c in &role.cannot {
                    lines.push(Line::from(Span::raw(fit(format!("  cannot: {c}")))));
                }
            }
        }
        if self.editing_folder() {
            lines.push(super::format_ui::styled_key_hints(
                "Enter Add folder · Esc Cancel", " · ",
            ));
            return lines;
        }
        lines.push(super::format_ui::styled_key_hints(
            if w < 58 { "Enter Start · ? Details · Esc Cancel" }
            else { "Enter Start · Up/Down Choose · ? Role details · Esc Cancel" },
            " · ",
        ));
        if self.selected().is_some_and(|r| r.sandboxed) {
            lines.push(super::format_ui::styled_key_hints(
                if w < 65 { "d Save · f Add folder · x Remove last" }
                else { "d Save as default · f Add folder · x Remove last · Tab Edit prompt" },
                " · ",
            ));
        } else {
            lines.push(super::format_ui::styled_key_hints(
                "d Save as default · Tab Edit prompt",
                " · ",
            ));
        }
        lines
    }
}

/// `head` + `path` + `tail` in `width` columns; a path too long loses its
/// start (shown as `…`), so the folder's own name stays visible.
fn fit_tail(head: &str, path: &str, tail: &str, width: usize) -> String {
    let room = width.saturating_sub(head.chars().count() + tail.chars().count());
    let n = path.chars().count();
    let shown = if n <= room {
        path.to_string()
    } else {
        let keep = room.saturating_sub(1);
        format!("…{}", path.chars().skip(n - keep).collect::<String>())
    };
    format!("{head}{shown}{tail}").chars().take(width).collect()
}

#[cfg(test)]
#[path = "access_picker_tests.rs"]
mod tests;
