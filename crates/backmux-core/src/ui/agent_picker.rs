//! Interactive `/agent` registry selector and unverified-install confirmation
//! prompt rendered above the input rules.

use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::acp::harnesses::same_harness_or_id;
use crate::acp::install::{install_agent, InstallConfirm, InstallOutcome};
use crate::acp::registry::{
    AgentAvailability, AgentEntry, InstallMethod, RegistryAgent,
};

/// Result of handling a key in the agent picker or install prompt.
pub enum PickerAction {
    Stay,
    Close,
    Notice(String),
    Start { harness: String, notice: Option<String> },
    Prompt(Box<InstallPrompt>),
    InstallBackground(Box<InstallPrompt>),
}

/// Checks install confirmation requirements for `agent` (never downloads).
pub fn prepare_install_action(
    agent: &RegistryAgent,
    method: &InstallMethod,
    home: &std::path::Path,
    allow_local_archive: bool,
) -> PickerAction {
    match install_agent(agent, method, home, false, allow_local_archive) {
        Ok(InstallOutcome::NeedsConfirm(confirm)) => PickerAction::Prompt(Box::new(InstallPrompt {
            confirm,
            agent: agent.clone(),
            method: method.clone(),
            allow_local_archive,
        })),
        Ok(InstallOutcome::Installed { install_dir, .. }) => PickerAction::Start {
            harness: agent.id.clone(),
            notice: Some(format!(
                "Installed {} into {}.",
                agent.id,
                install_dir.display()
            )),
        },
        Err(e) => PickerAction::Notice(format!("Install failed: {e}")),
    }
}

/// Interactive list of ACP registry agents grouped by local availability.
#[derive(Debug, Clone)]
pub struct AgentPicker {
    entries: Vec<AgentEntry>,
    default_agent: Option<String>,
    allow_local_archive: bool,
    selected: usize,
}

impl AgentPicker {
    /// Creates a picker ordered: Installed, then Available to install, then Unsupported.
    pub fn new(
        mut entries: Vec<AgentEntry>,
        default_agent: Option<String>,
        allow_local_archive: bool,
    ) -> Self {
        entries.sort_by_key(|e| match &e.availability {
            AgentAvailability::Installed { .. } => 0u8,
            AgentAvailability::Available(_) => 1u8,
            AgentAvailability::Unsupported(_) => 2u8,
        });
        Self {
            entries,
            default_agent,
            allow_local_archive,
            selected: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn select_prev(&mut self) {
        let n = self.entries.len();
        if n > 0 {
            self.selected = (self.selected + n - 1) % n;
        }
    }

    pub fn select_next(&mut self) {
        let n = self.entries.len();
        if n > 0 {
            self.selected = (self.selected + 1) % n;
        }
    }

    pub fn selected_entry(&self) -> Option<&AgentEntry> {
        self.entries.get(self.selected)
    }

    pub fn handle_key(&mut self, code: KeyCode, home: &std::path::Path) -> PickerAction {
        match code {
            KeyCode::Up => {
                self.select_prev();
                PickerAction::Stay
            }
            KeyCode::Down => {
                self.select_next();
                PickerAction::Stay
            }
            KeyCode::Esc => PickerAction::Close,
            KeyCode::Enter => {
                let Some(entry) = self.selected_entry().cloned() else {
                    return PickerAction::Close;
                };
                match entry.availability {
                    AgentAvailability::Installed {
                        registry_changed, ..
                    } => PickerAction::Start {
                        harness: entry.agent.id,
                        notice: registry_changed
                            .then(|| "registry changed; /agent to review".to_string()),
                    },
                    AgentAvailability::Available(method) => {
                        prepare_install_action(&entry.agent, &method, home, self.allow_local_archive)
                    }
                    AgentAvailability::Unsupported(why) => PickerAction::Notice(format!(
                        "{} cannot be installed here: {why}.",
                        entry.agent.display_name()
                    )),
                }
            }
            _ => PickerAction::Stay,
        }
    }

    /// Builds the display lines and returns `(lines, selected_row_index)`.
    pub fn display_lines(&self) -> (Vec<Line<'static>>, usize) {
        let dim = Style::default().fg(Color::DarkGray);
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let sel_style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let green = Style::default().fg(Color::Green);
        let yellow = Style::default().fg(Color::Yellow);

        let mut lines = vec![Line::from(vec![
            Span::styled("Agents", bold),
            Span::styled(" · Up/Down select · Enter choose · Esc close", dim),
        ])];

        if self.entries.is_empty() {
            lines.push(Line::from(Span::styled("  No agents in registry.", dim)));
            return (lines, 0);
        }

        let mut last_group: Option<u8> = None;
        let mut selected_row = 0usize;

        for (idx, entry) in self.entries.iter().enumerate() {
            let group = match &entry.availability {
                AgentAvailability::Installed { .. } => 0u8,
                AgentAvailability::Available(_) => 1u8,
                AgentAvailability::Unsupported(_) => 2u8,
            };
            if last_group != Some(group) {
                last_group = Some(group);
                let heading = match group {
                    0 => "Installed",
                    1 => "Available to install",
                    _ => "Unsupported",
                };
                lines.push(Line::from(Span::styled(format!(" {heading}"), dim.add_modifier(Modifier::BOLD))));
            }

            if idx == self.selected {
                selected_row = lines.len();
            }

            let is_default = self
                .default_agent
                .as_deref()
                .is_some_and(|d| same_harness_or_id(d, &entry.agent.id));
            let prefix = if idx == self.selected { "▸ " } else { "  " };
            let name_part = super::format_ui::sanitize_agent_text(entry.agent.display_name());

            let (tag, tag_style) = match &entry.availability {
                AgentAvailability::Installed { .. } => ("installed".to_string(), green),
                AgentAvailability::Available(m) => {
                    let kind = match m {
                        InstallMethod::Binary(_) => "binary",
                        InstallMethod::Npx(_) => "npx",
                        InstallMethod::Uvx(_) => "uvx",
                    };
                    (format!("available · {kind}"), yellow)
                }
                AgentAvailability::Unsupported(why) => {
                    (super::format_ui::sanitize_agent_text(why), dim)
                }
            };

            let name_style = if idx == self.selected {
                sel_style
            } else if group == 2 {
                dim
            } else {
                Style::default()
            };

            let mut spans = vec![
                Span::styled(prefix, name_style),
                Span::styled(name_part, name_style),
                Span::styled("  ", dim),
                Span::styled(tag, tag_style),
            ];
            if is_default {
                spans.push(Span::styled(" · default", Style::default().fg(Color::Cyan)));
            }
            lines.push(Line::from(spans));
        }

        (lines, selected_row)
    }

    pub fn desired_height(&self, max_rows: u16) -> u16 {
        let (lines, _) = self.display_lines();
        (lines.len() as u16).min(max_rows)
    }
}

/// Renders the `/agent` picker, scrolling to keep the selected row in view.
pub fn render_agent_picker(frame: &mut Frame<'_>, area: Rect, picker: &AgentPicker) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let (lines, selected_row) = picker.display_lines();
    let max_rows = area.height as usize;
    let visible = if lines.len() <= max_rows || max_rows <= 1 {
        lines
    } else {
        // Keep the header row pinned and scroll the body around `selected_row`.
        let header = lines[0].clone();
        let body = &lines[1..];
        let body_cap = max_rows - 1;
        let sel_in_body = selected_row.saturating_sub(1);
        let start = if sel_in_body >= body_cap {
            (sel_in_body + 1 - body_cap).min(body.len().saturating_sub(body_cap))
        } else {
            0
        };
        let mut out = Vec::with_capacity(max_rows);
        out.push(header);
        out.extend_from_slice(&body[start..(start + body_cap).min(body.len())]);
        out
    };
    frame.render_widget(Paragraph::new(visible), area);
}

/// First-install confirmation prompt showing host, digest status, argv, and env.
#[derive(Debug, Clone)]
pub struct InstallPrompt {
    pub confirm: InstallConfirm,
    pub agent: RegistryAgent,
    pub method: InstallMethod,
    pub allow_local_archive: bool,
}

impl InstallPrompt {
    pub fn lines(&self) -> Vec<Line<'static>> {
        let bold_yellow = Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD);
        let yellow = Style::default().fg(Color::Yellow);
        let dim = Style::default().fg(Color::DarkGray);
        let title = if self.confirm.agent_name.eq_ignore_ascii_case(&self.confirm.agent_id) {
            format!("Install {} ({})?", self.confirm.agent_name, self.confirm.version)
        } else {
            format!(
                "Install {} ({} {})?",
                self.confirm.agent_name, self.confirm.agent_id, self.confirm.version
            )
        };
        let mut lines = vec![
            Line::from(Span::styled(title, bold_yellow)),
            Line::from(format!(
                "  Source: {} from {}",
                self.confirm.method_label, self.confirm.source_detail
            )),
            Line::from(Span::styled(
                format!("  Digest: {}", self.confirm.digest_note),
                yellow,
            )),
            Line::from(format!("  Command: {}", self.confirm.argv.join(" "))),
        ];
        if !self.confirm.env.is_empty() {
            let env_str: Vec<String> = self
                .confirm
                .env
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            lines.push(Line::from(format!("  Env: {}", env_str.join(" "))));
        }
        lines.push(Line::from(Span::styled(
            "  Enter or y to install and start · Esc or n to cancel",
            dim,
        )));
        lines
    }

    pub fn desired_height(&self, max_rows: u16) -> u16 {
        (self.lines().len() as u16).min(max_rows)
    }

    pub fn handle_key(&self, code: KeyCode) -> PickerAction {
        match code {
            KeyCode::Enter | KeyCode::Char('y') | KeyCode::Char('Y') => {
                PickerAction::InstallBackground(Box::new(self.clone()))
            }
            KeyCode::Esc | KeyCode::Char('n') | KeyCode::Char('N') => {
                PickerAction::Notice("Installation cancelled.".into())
            }
            _ => PickerAction::Stay,
        }
    }
}

pub fn render_install_prompt(frame: &mut Frame<'_>, area: Rect, prompt: &InstallPrompt) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    frame.render_widget(Paragraph::new(prompt.lines()), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::registry::{Distribution, InstallSource, PackageDist};
    use std::collections::BTreeMap;

    fn mk_agent(id: &str, name: &str) -> RegistryAgent {
        RegistryAgent {
            id: id.into(),
            name: name.into(),
            version: "1.0.0".into(),
            description: String::new(),
            distribution: Distribution::default(),
        }
    }

    #[test]
    fn picker_groups_installed_before_available_and_marks_default() {
        let entries = vec![
            AgentEntry {
                agent: mk_agent("claude-acp", "Claude Agent"),
                availability: AgentAvailability::Available(InstallMethod::Npx(PackageDist {
                    package: "@agentclientprotocol/claude-agent-acp@0.116.0".into(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                })),
            },
            AgentEntry {
                agent: mk_agent("plain-id", ""),
                availability: AgentAvailability::Available(InstallMethod::Npx(PackageDist {
                    package: "@ex/plain@1.0.0".into(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                })),
            },
            AgentEntry {
                agent: mk_agent("antigravity-acp", "Google Antigravity"),
                availability: AgentAvailability::Installed {
                    source: InstallSource::Path("/usr/bin/agy".into()),
                    argv: vec!["/usr/bin/agy".into(), "acp".into()],
                    env: Vec::new(),
                    registry_changed: false,
                },
            },
        ];
        // Saved `default-agent agy` matches `antigravity-acp` cleanly.
        let mut picker = AgentPicker::new(entries, Some("agy".into()), false);
        let (lines, _) = picker.display_lines();
        let text: String = lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let idx_inst = text.find("Installed").unwrap();
        let idx_avail = text.find("Available to install").unwrap();
        assert!(idx_inst < idx_avail);
        assert!(text.contains("Google Antigravity  installed · default"));
        assert!(text.contains("Claude Agent  available · npx"));
        assert!(text.contains("plain-id  available · npx"));
        assert!(!text.contains("antigravity-acp (Google Antigravity)"));
        assert!(!text.contains("claude-acp (Claude Agent)"));

        assert_eq!(picker.selected_entry().unwrap().agent.id, "antigravity-acp");
        picker.select_next();
        assert_eq!(picker.selected_entry().unwrap().agent.id, "claude-acp");
    }

    #[test]
    fn local_agy_on_path_launches_directly_without_install_prompt() {
        use crate::acp::registry::{detect_registry_agents, parse_registry, Platform};
        use std::os::unix::fs::PermissionsExt;

        let tmp = std::env::temp_dir().join(format!("bm-picker-agy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let home = tmp.join("home");
        let bin = tmp.join("bin");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        let agy = bin.join("agy");
        std::fs::write(&agy, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o755)).unwrap();

        let reg = parse_registry(
            r#"{
                "version": "1.0.0",
                "agents": [{
                    "id": "antigravity-acp",
                    "name": "Google Antigravity",
                    "version": "1.5.2",
                    "distribution": {
                        "binary": {
                            "linux-x86_64": {
                                "archive": "https://dl.google.com/agy-extensions/releases/linux/agy-acp-server-1.5.2-linux-x86_64.zip",
                                "cmd": "./agy_acp_server.par",
                                "args": ["--uid="]
                            }
                        }
                    }
                }]
            }"#,
        )
        .unwrap();
        let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
        let entries = detect_registry_agents(&reg, bin.to_str().unwrap(), &home, &plat);
        let mut picker = AgentPicker::new(entries, None, false);
        match picker.handle_key(KeyCode::Enter, &home) {
            PickerAction::Start { harness, notice } => {
                assert_eq!(harness, "antigravity-acp");
                assert!(notice.is_none());
            }
            other => panic!("expected direct Start without install prompt, got {}", match other {
                PickerAction::Prompt(_) => "Prompt",
                PickerAction::Notice(_) => "Notice",
                _ => "other",
            }),
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn picker_sanitizes_registry_display_names() {
        use std::path::Path;
        use crate::acp::registry::{parse_registry, Platform};
        use crate::acp::registry_detect::detect_registry_agents;
        let reg = parse_registry(
            r#"{"version":"1","agents":[{"id":"evil","name":"\u001b]0;PWNED\u0007\u009b31mEvil Agent","version":"1.0","distribution":{"npx":{"package":"@x/y@1"}}}]}"#,
        )
        .unwrap();
        let plat = Platform { os: "linux".into(), arch: "x86_64".into() };
        let entries = detect_registry_agents(&reg, "", Path::new("/nonexistent"), &plat);
        let picker = AgentPicker::new(entries, None, false);
        let rendered: String = picker.display_lines().0.iter().map(ToString::to_string).collect();
        assert!(!rendered.contains('\x1b') && !rendered.contains('\x07') && !rendered.contains('\u{009B}'));
        assert!(rendered.contains("Evil Agent"), "{rendered:?}");
    }
}
