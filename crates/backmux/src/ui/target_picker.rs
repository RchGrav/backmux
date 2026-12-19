//! Inline process picker opened when a `<target>` slash command (such as
//! `/attach`, `/screenshot`, `/logs`, `/info`, `/end`, `/open`) is run with no
//! arguments in `backmux interface`.

use std::process::{Command, Stdio};

use crossterm::event::KeyCode;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::agent_cmd::resolve_unchanged_self_exe;
use super::format_ui::sanitize_agent_text;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetFilter {
    Running,
    Stopped,
    All,
}

/// Returns the process filter for a bare `<target>` slash command, or `None`
/// if the command does not take a single interactive process target.
pub fn target_picker_filter(cmd: &str) -> Option<TargetFilter> {
    match cmd {
        "attach" | "console" | "screenshot" | "end" | "stop" | "kill" | "tail" | "top" | "ports" => {
            Some(TargetFilter::Running)
        }
        "start" => Some(TargetFilter::Stopped),
        "logs" | "info" | "inspect" | "restart" | "open" => Some(TargetFilter::All),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetRow {
    pub id: String,
    pub name: String,
    pub state: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetAction {
    Stay,
    Cancel,
    Run {
        cmd: String,
        target: String,
        needs_tty: bool,
    },
}

pub struct TargetPicker {
    cmd: String,
    needs_tty: bool,
    rows: Vec<TargetRow>,
    sel: usize,
}

impl TargetPicker {
    pub fn open(cmd: &str, filter: TargetFilter, needs_tty: bool) -> Result<Self, String> {
        let rows = load_targets(filter)?;
        if rows.is_empty() {
            return Err(match filter {
                TargetFilter::Running => format!(
                    "No running processes for /{cmd}. Use /shell, /open, or /agent to start one."
                ),
                TargetFilter::Stopped => format!(
                    "No stopped processes for /{cmd}. Use /list all to view all processes."
                ),
                TargetFilter::All => format!(
                    "No processes found for /{cmd}. Use /shell, /open, or /agent to start one."
                ),
            });
        }
        Ok(Self {
            cmd: cmd.to_string(),
            needs_tty,
            rows,
            sel: 0,
        })
    }

    pub fn handle_key(&mut self, code: KeyCode) -> TargetAction {
        match code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.sel = self.sel.saturating_sub(1);
                TargetAction::Stay
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.sel + 1 < self.rows.len() {
                    self.sel += 1;
                }
                TargetAction::Stay
            }
            KeyCode::Esc => TargetAction::Cancel,
            KeyCode::Enter => match self.rows.get(self.sel) {
                Some(row) => TargetAction::Run {
                    cmd: self.cmd.clone(),
                    target: if row.name.is_empty() {
                        row.id.clone()
                    } else {
                        row.name.clone()
                    },
                    needs_tty: self.needs_tty,
                },
                None => TargetAction::Cancel,
            },
            _ => TargetAction::Stay,
        }
    }

    pub(super) fn panel(&self, width: u16) -> super::selection::Selection {
        let rows = self.rows.len().min(8);
        super::selection::Selection::single_rows(self.render_lines(width), 1..1 + rows, self.sel.min(7), 1)
    }

    pub fn render_lines(&self, width: u16) -> Vec<Line<'static>> {
        let w = usize::from(width).max(20);
        let fit = |s: String| -> String { sanitize_agent_text(&s).chars().take(w).collect() };
        let bold = Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD);
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines = vec![Line::from(Span::styled(
            fit(format!("Select a process for /{}", self.cmd)),
            bold,
        ))];
        let max_vis = 8usize;
        let start = self.sel.saturating_sub(max_vis - 1);
        let end = (start + max_vis).min(self.rows.len());
        let name_w = self.rows[start..end]
            .iter()
            .map(|r| r.name.chars().count().max(r.id.chars().count().min(12)))
            .max()
            .unwrap_or(0)
            .min(24);
        for (i, row) in self.rows[start..end].iter().enumerate() {
            let idx = start + i;
            let marker = if idx == self.sel { "▸ " } else { "  " };
            let label = if row.name.is_empty() { &row.id } else { &row.name };
            let detail = if row.command.is_empty() {
                format!("[{}]", row.state)
            } else {
                format!("[{}] {}", row.state, row.command)
            };
            let style = if idx == self.sel {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            lines.push(Line::from(Span::styled(
                fit(format!("{marker}{label:<name_w$}  {detail}")),
                style,
            )));
        }
        lines.push(Line::from(Span::styled(
            if w < 52 { fit(format!("Enter /{} · Esc Cancel", self.cmd)) }
            else { fit(format!("Enter /{} · Up/Down Choose · Esc Cancel", self.cmd)) },
            dim,
        )));
        lines
    }
}

fn load_targets(filter: TargetFilter) -> Result<Vec<TargetRow>, String> {
    let exe = resolve_unchanged_self_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("list");
    if filter != TargetFilter::Running {
        cmd.arg("all");
    }
    cmd.arg("--json").stdin(Stdio::null());
    let out = cmd.output().map_err(|e| format!("cannot list processes: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("could not list processes: {}", err.trim()));
    }
    let items: Vec<Value> =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid process list: {e}"))?;
    let mut rows = Vec::new();
    for item in items {
        let state = item
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        let is_running = state.eq_ignore_ascii_case("running");
        match filter {
            TargetFilter::Running if !is_running => continue,
            TargetFilter::Stopped if is_running => continue,
            _ => {}
        }
        let id = item.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let name = item.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        if id.is_empty() && name.is_empty() {
            continue;
        }
        let command = item
            .get("command")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                item.get("argv")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_default();
        rows.push(TargetRow { id, name, state, command });
    }
    Ok(rows)
}
