//! Status line state and rendering for the Backmux interface.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

/// Active permission policy badge displayed on the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusPolicy {
    AllowAll,
    Named(String),
}

/// Attached agent details displayed on the right side of the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStatus {
    pub harness: String,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub mode: Option<String>,
    pub speed: Option<String>,
    pub machine: Option<String>,
}

impl AgentStatus {
    /// Formats the right-side agent summary
    /// (`harness · model · thinking: level · mode: name · speed: level · machine`).
    pub fn format_right(&self) -> String {
        let mut parts = vec![self.harness.clone()];
        if let Some(model) = self.model.as_deref().filter(|s| !s.is_empty()) {
            parts.push(model.to_string());
        }
        if let Some(thinking) = self.thinking.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("thinking: {thinking}"));
        }
        if let Some(mode) = self.mode.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("mode: {mode}"));
        }
        if let Some(speed) = self.speed.as_deref().filter(|s| !s.is_empty()) {
            parts.push(format!("speed: {speed}"));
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
    /// Active non-interactive permission policy (`skipping permissions` or `policy: <name>`).
    pub policy: Option<StatusPolicy>,
    /// Whether the attached agent is running inside a sandbox.
    pub sandboxed: Option<bool>,
    /// Transient exit confirmation hint (e.g. "Press Ctrl-C again to exit").
    pub exit_hint: Option<String>,
}

impl Default for StatusState {
    fn default() -> Self {
        Self {
            session: SessionState::IdleNoAgent,
            agent: None,
            agents_off: false,
            policy: None,
            sandboxed: None,
            exit_hint: None,
        }
    }
}

impl StatusState {
    fn base_left_text(&self) -> String {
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
            SessionState::WaitingForController { ref who } => {
                format!("waiting for {who} · watching")
            }
        }
    }

    /// Formats the left-side session state label, including policy and sandbox badges.
    pub fn left_text(&self) -> String {
        if let Some(hint) = self.exit_hint.as_deref() {
            return hint.to_string();
        }
        let mut text = self.base_left_text();
        if self.agents_off {
            return text;
        }
        match &self.policy {
            None => {}
            Some(StatusPolicy::AllowAll) => text.push_str(" · skipping permissions"),
            Some(StatusPolicy::Named(name)) => text.push_str(&format!(" · policy: {name}")),
        }
        match self.sandboxed {
            Some(true) => text.push_str(" · sandboxed"),
            Some(false) => text.push_str(" · not sandboxed"),
            None => {}
        }
        text
    }

    fn left_line(&self) -> Line<'static> {
        if let Some(hint) = self.exit_hint.as_deref() {
            return Line::from(Span::styled(
                hint.to_string(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        let dim = Style::default().fg(Color::DarkGray);
        let base = self.base_left_text();
        if self.agents_off {
            return Line::from(Span::styled(base, dim));
        }
        let mut spans = vec![Span::styled(base, dim)];
        match &self.policy {
            None => {}
            Some(StatusPolicy::AllowAll) => {
                spans.push(Span::styled(" · ", dim));
                spans.push(Span::styled(
                    "skipping permissions",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            Some(StatusPolicy::Named(name)) => {
                spans.push(Span::styled(" · ", dim));
                spans.push(Span::styled(
                    format!("policy: {name}"),
                    Style::default().fg(Color::Cyan),
                ));
            }
        }
        match self.sandboxed {
            Some(true) => {
                spans.push(Span::styled(" · ", dim));
                spans.push(Span::styled("sandboxed", Style::default().fg(Color::Green)));
            }
            Some(false) => {
                spans.push(Span::styled(" · ", dim));
                spans.push(Span::styled(
                    "not sandboxed",
                    Style::default().fg(Color::Yellow),
                ));
            }
            None => {}
        }
        Line::from(spans)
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
    let left_line = status.left_line();
    let right = status.right_text();
    let style = Style::default().fg(Color::DarkGray);

    if right.is_empty() {
        frame.render_widget(Paragraph::new(left_line), area);
        return;
    }

    let left_len = status.left_text().chars().count() as u16;
    let right_len = right.chars().count() as u16;
    let (left_width, right_width) = if left_len.saturating_add(1).saturating_add(right_len) <= area.width {
        (area.width.saturating_sub(right_len.saturating_add(1)), right_len)
    } else {
        let lw = left_len.min(area.width);
        let rw = area.width.saturating_sub(lw.saturating_add(1));
        (lw, rw)
    };
    if right_width == 0 {
        frame.render_widget(Paragraph::new(left_line), area);
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length(left_width),
            Constraint::Length(1),
            Constraint::Length(right_width),
        ])
        .split(area);

    frame.render_widget(Paragraph::new(left_line), chunks[0]);
    frame.render_widget(
        Paragraph::new(Line::from(right))
            .style(style)
            .alignment(Alignment::Right),
        chunks[2],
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
        let off = StatusState {
            agents_off: true,
            ..StatusState::default()
        };
        assert_eq!(off.left_text(), "idle · no agents");
    }

    #[test]
    fn attached_agent_formats_right_side_and_policy_badges() {
        let s = StatusState {
            session: SessionState::Idle { controlling: true },
            agent: Some(AgentStatus {
                harness: "claude".into(),
                model: Some("opus".into()),
                thinking: Some("high".into()),
                mode: Some("Plan".into()),
                speed: Some("fast".into()),
                machine: Some("pi".into()),
            }),
            agents_off: false,
            policy: Some(StatusPolicy::AllowAll),
            sandboxed: Some(false),
            exit_hint: None,
        };
        assert_eq!(
            s.left_text(),
            "idle · controller · skipping permissions · not sandboxed"
        );
        assert_eq!(
            s.right_text(),
            "claude · opus · thinking: high · mode: Plan · speed: fast · pi"
        );
        let named = StatusState {
            session: SessionState::Running { controlling: false },
            agent: Some(AgentStatus {
                harness: "codex".into(),
                model: None,
                thinking: Some("low".into()),
                mode: None,
                speed: None,
                machine: None,
            }),
            agents_off: false,
            policy: Some(StatusPolicy::Named("strict".into())),
            sandboxed: Some(true),
            exit_hint: None,
        };
        assert_eq!(
            named.left_text(),
            "running · watching · policy: strict · sandboxed"
        );
        assert_eq!(named.right_text(), "codex · thinking: low");
    }
}
