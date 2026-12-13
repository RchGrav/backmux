//! Interactive `/agent` registry selector and unverified-install confirmation
//! prompt rendered above the input rules.

use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::format_ui::sanitize_agent_text;
use crate::acp::harnesses::same_harness_or_id;
use crate::acp::install::{install_agent, InstallConfirm, InstallOutcome};
use crate::acp::registry::{AgentAvailability, AgentEntry, InstallMethod, RegistryAgent};

/// Result of handling a key in the agent picker or install prompt.
pub enum PickerAction {
    Routed(String,crate::bmux::gateway::Route),
    Resume,
    Stay,
    Close,
    Notice(String),
    Start {
        harness: String,
        notice: Option<String>,
    },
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
        Ok(InstallOutcome::NeedsConfirm(confirm)) => {
            PickerAction::Prompt(Box::new(InstallPrompt {
                confirm,
                agent: agent.clone(),
                method: method.clone(),
                allow_local_archive,
            }))
        }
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
#[derive(Debug)]
pub struct AgentPicker {
    pub(super) browser: super::connection::Browser,
    visible: Vec<usize>,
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
            AgentAvailability::InstalledNeedsAdapter { .. } => 1u8,
            AgentAvailability::Available(_) => 2u8,
            AgentAvailability::Unsupported(_) => 3u8,
        });
        Self {
            browser: Default::default(),
            visible: (0..entries.len()).collect(),
            entries,
            default_agent,
            allow_local_archive,
            selected: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.visible.is_empty()
    }

    pub fn select_prev(&mut self) {
        let n = self.visible.len();
        if n > 0 {
            self.selected = (self.selected + n - 1) % n;
        }
    }

    pub fn select_next(&mut self) {
        let n = self.visible.len();
        if n > 0 {
            self.selected = (self.selected + 1) % n;
        }
    }

    pub fn selected_entry(&self) -> Option<&AgentEntry> {
        self.visible.get(self.selected).map(|&i| &self.entries[i])
    }

    pub fn handle_key(&mut self, code: KeyCode, home: &std::path::Path) -> PickerAction {
        self.key(code, home, None, None)
    }

    pub(super) fn key(
        &mut self,
        code: KeyCode,
        home: &std::path::Path,
        _store: Option<&std::path::Path>,
        wake: Option<super::wakeup::WakeSender>,
    ) -> PickerAction {
        let previous = self.browser.agent_query().to_owned();
        let handled = self.browser.key(code, self.visible.get(self.selected).map(|i| &self.entries[*i]), wake);
        if self.browser.agent_query() != previous {
            let query = self.browser.agent_query().trim().to_lowercase();
            self.visible = (0..self.entries.len())
                .filter(|&i| crate::bmux::matches_agent(&self.entries[i], &query))
                .collect();
            self.selected = 0;
        }
        if let Some(action)=handled {
            return action;
        }
        match code {
            KeyCode::Home | KeyCode::End | KeyCode::PageUp | KeyCode::PageDown => {
                let end = self.visible.len().saturating_sub(1);
                self.selected = match code {
                    KeyCode::Home => 0,
                    KeyCode::End => end,
                    KeyCode::PageUp => self.selected.saturating_sub(8),
                    _ => (self.selected + 8).min(end),
                };
                PickerAction::Stay
            }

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
                    return PickerAction::Stay;
                };
                match entry.availability {
                    AgentAvailability::Installed {
                        registry_changed, ..
                    } => PickerAction::Start {
                        harness: entry.agent.id,
                        notice: registry_changed
                            .then(|| "registry changed; /agent to review".to_string()),
                    },
                    AgentAvailability::InstalledNeedsAdapter { method, .. } => {
                        match prepare_install_action(
                            &entry.agent,
                            &method,
                            home,
                            self.allow_local_archive,
                        ) {
                            PickerAction::Prompt(prompt) => PickerAction::InstallBackground(prompt),
                            other => other,
                        }
                    }
                    AgentAvailability::Available(method) => prepare_install_action(
                        &entry.agent,
                        &method,
                        home,
                        self.allow_local_archive,
                    ),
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

        if self.visible.is_empty() {
            lines.push(Line::from(Span::styled("  No agents in registry.", dim)));
            return (lines, 0);
        }

        let mut last_group: Option<u8> = None;
        let mut selected_row = 0usize;

        for (idx, &i) in self.visible.iter().enumerate() {
            let entry = &self.entries[i];
            let group = match &entry.availability {
                AgentAvailability::Installed { .. }
                | AgentAvailability::InstalledNeedsAdapter { .. } => 0u8,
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
                lines.push(Line::from(Span::styled(
                    format!(" {heading}"),
                    dim.add_modifier(Modifier::BOLD),
                )));
            }

            if idx == self.selected {
                selected_row = lines.len();
            }

            let is_default = self
                .default_agent
                .as_deref()
                .is_some_and(|d| same_harness_or_id(d, &entry.agent.id));
            let prefix = if idx == self.selected { "▸ " } else { "  " };
            let name_part = sanitize_agent_text(entry.display_name());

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
            ];
            match &entry.availability {
                AgentAvailability::Installed { .. } => {
                    spans.push(Span::styled("installed".to_string(), green));
                }
                AgentAvailability::InstalledNeedsAdapter { .. } => {
                    spans.push(Span::styled("installed".to_string(), green));
                    spans.push(Span::styled(
                        " · downloads its adapter when started".to_string(),
                        dim,
                    ));
                }
                AgentAvailability::Available(m) => {
                    let kind = match m {
                        InstallMethod::Binary(_) => "binary",
                        InstallMethod::Npx(_) => "npx",
                        InstallMethod::Uvx(_) => "uvx",
                    };
                    spans.push(Span::styled(format!("available · {kind}"), yellow));
                }
                AgentAvailability::Unsupported(why) => {
                    spans.push(Span::styled(sanitize_agent_text(why), dim));
                }
            }
            if is_default {
                spans.push(Span::styled(" · default", Style::default().fg(Color::Cyan)));
            }
            lines.push(Line::from(spans));
        }

        (lines, selected_row)
    }

    pub fn mouse(&self,event:crossterm::event::MouseEvent)->Vec<KeyCode>{
        self.browser.mouse(event,self.selected)
    }
    pub fn desired_height(&self, max_rows: u16) -> u16 {
        max_rows.min(self.browser.height())
    }
}

pub fn render_agent_picker(frame: &mut Frame<'_>, area: Rect, picker: &AgentPicker) {
    let (mut lines, _) = picker.display_lines();
    picker.browser.area.set(area);
    if picker.visible.is_empty() {
        lines.clear();
    }
    let wide = area.width >= 94 && area.height >= 9 && picker.browser.agents();
    let (list, details) = if wide {
        use ratatui::layout::{Constraint, Layout};
        let [list, details] =
            Layout::horizontal([Constraint::Percentage(66), Constraint::Fill(1)]).areas(area);
        (list, Some(details))
    } else {
        (area, None)
    };
    if let (Some(rect), Some(entry)) = (details, picker.selected_entry()) {
        use ratatui::widgets::{Block, Borders, Wrap};
        let dim = Style::default().fg(Color::DarkGray);
        let accent = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let mut info = vec![
            Line::styled(sanitize_agent_text(entry.display_name()), accent),
            Line::styled(
                format!(
                    "Registry version {}",
                    sanitize_agent_text(&entry.agent.version)
                ),
                dim,
            ),
            Line::default(),
            Line::from(sanitize_agent_text(&entry.agent.description)),
        ];
        if entry.registry_changed() {
            info.insert(
                2,
                Line::styled(
                    "Registry launch settings changed",
                    Style::default().fg(Color::Yellow),
                ),
            );
        }
        let block = Block::default()
            .borders(Borders::LEFT)
            .border_style(dim)
            .padding(ratatui::widgets::Padding::horizontal(1));
        frame.render_widget(
            Paragraph::new(info).block(block).wrap(Wrap { trim: true }),
            rect,
        );
    }
    let visible = picker.browser.lines(
        lines.into_iter().skip(1).filter(|l|l.spans.len()>1).collect(),
        &picker.visible.iter().map(|i|&picker.entries[*i]).collect::<Vec<_>>(),
        picker.selected,
        list.width,
        area.height.into(),
    );
    frame.render_widget(Paragraph::new(visible), list);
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
        let clean_name = sanitize_agent_text(&self.confirm.agent_name);
        let clean_id = sanitize_agent_text(&self.confirm.agent_id);
        let clean_ver = sanitize_agent_text(&self.confirm.version);
        let title = if clean_name.eq_ignore_ascii_case(&clean_id) {
            format!("Install {clean_name} ({clean_ver})?")
        } else {
            format!("Install {clean_name} ({clean_id} {clean_ver})?")
        };
        let mut lines = vec![
            Line::from(Span::styled(title, bold_yellow)),
            Line::from(format!(
                "  Source: {} from {}",
                sanitize_agent_text(&self.confirm.method_label),
                sanitize_agent_text(&self.confirm.source_detail)
            )),
            Line::from(Span::styled(
                format!(
                    "  Digest: {}",
                    sanitize_agent_text(&self.confirm.digest_note)
                ),
                yellow,
            )),
            Line::from(format!(
                "  Command: {}",
                sanitize_agent_text(&self.confirm.argv.join(" "))
            )),
        ];
        if !self.confirm.env.is_empty() {
            let env_str: Vec<String> = self
                .confirm
                .env
                .iter()
                .map(|(k, v)| format!("{}={}", sanitize_agent_text(k), sanitize_agent_text(v)))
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
