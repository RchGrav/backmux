//! Status line state and rendering for the Backmux interface.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use ratatui::Frame;

/// Attached agent details displayed on the right side of the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStatus {
    pub harness: String,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub machine: Option<String>,
}

impl AgentStatus {
    /// Formats the right-side agent summary (`harness · model · thinking: level · machine`).
    pub fn format_right(&self) -> String {
        let mut parts = vec![self.harness.clone()];
        if let Some(model) = self.model.as_deref().filter(|s| !s.is_empty()) {
            parts.push(model.to_string());
        }
        if let Some(thinking) = self.thinking.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("thinking: {thinking}"));
        }
        if let Some(machine) = self.machine.as_deref().filter(|s| !s.is_empty()) {
            parts.push(machine.to_string());
        }
        parts.join(" · ")
    }
}

/// Session state shown on the left side of the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    IdleNoAgent,
    /// An agent is being started or joined.
    Connecting,
    Idle { controlling: bool },
    Running { controlling: bool },
    Stopping { controlling: bool },
    WaitingForUser { controlling: bool, count: usize },
    /// A watching pane: the agent waits for the controller (`who`) to
    /// answer a permission request.
    WaitingForController { who: String },
}

/// Complete status line state rendered directly beneath the lower input rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusState {
    pub session: SessionState,
    pub agent: Option<AgentStatus>,
    /// The `agent-features off` setting: the status line says "no agents".
    pub agents_off: bool,
}

impl Default for StatusState {
    fn default() -> Self {
        Self {
            session: SessionState::IdleNoAgent,
            agent: None,
            agents_off: false,
        }
    }
}

impl StatusState {
    /// Formats the left-side session state label.
    pub fn left_text(&self) -> String {
        match self.session {
            SessionState::IdleNoAgent if self.agents_off => "idle · no agents".to_string(),
            SessionState::IdleNoAgent => "idle · no agent".to_string(),
            SessionState::Connecting => "connecting".to_string(),
            SessionState::Idle { controlling } => {
                format!("idle · {}", role_label(controlling))
            }
            SessionState::Running { controlling } => {
                format!("running · {}", role_label(controlling))
            }
            SessionState::Stopping { controlling } => {
                format!("stopping · {}", role_label(controlling))
            }
            SessionState::WaitingForUser { controlling, count } => {
                format!("waiting for you ({count}) · {}", role_label(controlling))
            }
            SessionState::WaitingForController { ref who } => format!("waiting for {who} · watching"),
        }
    }

    /// Formats the right-side attached agent label, or empty when no agent is attached.
    pub fn right_text(&self) -> String {
        self.agent
            .as_ref()
            .map(AgentStatus::format_right)
            .unwrap_or_default()
    }
}

fn role_label(controlling: bool) -> &'static str {
    if controlling {
        "controller"
    } else {
        "watching"
    }
}

/// Renders the one-row status line with session state on the left and attached
/// agent details on the right.
pub fn render_status_line(frame: &mut Frame<'_>, area: Rect, status: &StatusState) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let left = status.left_text();
    let right = status.right_text();
    let style = Style::default().fg(Color::DarkGray);

    if right.is_empty() {
        frame.render_widget(Paragraph::new(Line::from(left)).style(style), area);
        return;
    }

    let right_width = (right.chars().count() as u16).min(area.width);
    let left_width = area.width.saturating_sub(right_width.saturating_add(1));
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_width),
            Constraint::Min(right_width),
        ])
        .split(area);

    frame.render_widget(Paragraph::new(Line::from(left)).style(style), chunks[0]);
    frame.render_widget(
        Paragraph::new(Line::from(right))
            .style(style)
            .alignment(Alignment::Right),
        chunks[1],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_status_is_idle_no_agent() {
        let s = StatusState::default();
        assert_eq!(s.left_text(), "idle · no agent");
        assert_eq!(s.right_text(), "");
        let off = StatusState { agents_off: true, ..StatusState::default() };
        assert_eq!(off.left_text(), "idle · no agents");
    }

    #[test]
    fn attached_agent_formats_right_side() {
        let s = StatusState {
            session: SessionState::Idle { controlling: true },
            agent: Some(AgentStatus {
                harness: "claude".into(),
                model: Some("opus".into()),
                thinking: Some("high".into()),
                machine: Some("pi".into()),
            }),
            agents_off: false,
        };
        assert_eq!(s.left_text(), "idle · controller");
        assert_eq!(s.right_text(), "claude · opus · thinking: high · pi");
        let watching = StatusState {
            session: SessionState::Running { controlling: false },
            agent: Some(AgentStatus { harness: "codex".into(), model: None, thinking: Some("low".into()), machine: None }),
            agents_off: false,
        };
        assert_eq!(watching.left_text(), "running · watching");
        assert_eq!(watching.right_text(), "codex · thinking: low");
    }
}
