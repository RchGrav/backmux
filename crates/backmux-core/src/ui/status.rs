//! Status line state and rendering for the Backmux interface.

use super::format_ui::sanitize_agent_text;
use super::input_wrap::display_width;
use super::menu_render::truncate_width;
use ratatui::layout::Rect;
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
    pub provider: Option<String>,
    pub model: Option<String>,
    pub context: Option<String>,
    pub thinking: Option<String>,
    pub mode: Option<String>,
    pub speed: Option<String>,
    pub machine: Option<String>,
}

fn label(s: &str) -> String {
    sanitize_agent_text(s)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

impl AgentStatus {
    pub fn format_right(&self) -> String {
        self.fit(usize::MAX)
    }

    // Keep the remote machine, provider and context visible before adding
    // optional settings. Never split a setting's label from its value.
    fn fit(&self, width: usize) -> String {
        let harness = label(&self.harness);
        let provider = self
            .provider
            .as_deref()
            .map(label)
            .filter(|s| !s.is_empty());
        let model = self.model.as_deref().map(label).filter(|s| !s.is_empty());
        let machine = self.machine.as_deref().map(label).filter(|s| !s.is_empty());
        let min = display_width(&harness) + provider.as_deref().map_or(0, |s| 3 + display_width(s));
        let mut tail = String::new();
        if let Some(host) = machine {
            if min + 3 + display_width(&host) <= width {
                tail = format!(" · {host}");
            }
        }
        if let Some(n) = &self.context {
            for suffix in [format!(" · {n} context"), format!(" · {n} ctx")] {
                if min + display_width(&tail) + display_width(&suffix) <= width {
                    tail.push_str(&suffix);
                    break;
                }
            }
        }
        let space = width - display_width(&tail);
        let mut text = harness;
        if let Some(p) = provider {
            if display_width(&text) + 3 + display_width(&p) > space {
                return truncate_width(&p, space);
            }
            text.push_str(" · ");
            text.push_str(&p);
        }
        if let Some(model) = model {
            let room = space.saturating_sub(display_width(&text) + 3);
            if room >= display_width(&model) || room >= 6 {
                text.push_str(" · ");
                text.push_str(&truncate_width(&model, room));
            }
        }
        for (key, value) in [
            ("thinking", &self.thinking),
            ("mode", &self.mode),
            ("speed", &self.speed),
        ] {
            if let Some(v) = value.as_deref().map(label).filter(|s| !s.is_empty()) {
                let field = format!(" · {key}: {v}");
                if display_width(&text) + display_width(&field) <= space {
                    text.push_str(&field);
                }
            }
        }
        truncate_width(&text, space) + &tail
    }
}

/// Session state shown on the left side of the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    IdleNoAgent,
    /// An agent is being started or joined.
    Connecting,
    Idle {
        controlling: bool,
    },
    Running {
        controlling: bool,
    },
    RequiresAction { controlling: bool },
    Unknown { controlling: bool },
    Background { controlling: bool, count: usize },
    Stopping {
        controlling: bool,
    },
    WaitingForUser {
        controlling: bool,
        count: usize,
    },
    /// A watching pane: the agent waits for the controller (`who`) to
    /// answer a permission request.
    WaitingForController {
        who: String,
    },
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
    pub api_status: Option<String>,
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
            api_status: None,
        }
    }
}

impl StatusState {
    fn base_left_text(&self) -> String {
        if let Some(text) = &self.api_status {
            match self.session {
                SessionState::IdleNoAgent => return label(text),
                SessionState::Idle { controlling } => return format!("{} · {}", label(text), role_label(controlling)),
                _ => {}
            }
        }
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
            SessionState::RequiresAction { controlling } => {
                format!("waiting for action · {}", role_label(controlling))
            }
            SessionState::Unknown { controlling } => {
                format!("state unknown · {}", role_label(controlling))
            }
            SessionState::Background { controlling, count } => {
                format!("{count} in background · {}", role_label(controlling))
            }
            SessionState::Stopping { controlling } => {
                format!("stopping · {}", role_label(controlling))
            }
            SessionState::WaitingForUser { controlling, count } => {
                format!("waiting for you ({count}) · {}", role_label(controlling))
            }
            SessionState::WaitingForController { ref who } => {
                format!("waiting for {} · watching", label(who))
            }
        }
    }

    /// Formats the left-side session state label, including policy and sandbox badges.
    pub fn left_text(&self) -> String {
        self.left_line(usize::MAX).to_string()
    }

    fn left_line(&self, width: usize) -> Line<'static> {
        let warn = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
        let dim = Style::new().fg(Color::DarkGray);
        if let Some(hint) = self.exit_hint.as_deref() {
            return Line::styled(truncate_width(hint, width), warn);
        }
        let mut base = self.base_left_text();
        if self.agents_off {
            return Line::styled(truncate_width(&base, width), dim);
        }
        let sandbox = self.sandboxed.map(|on| {
            if on {
                Span::styled("sandboxed", Style::new().fg(Color::Green))
            } else {
                Span::styled("not sandboxed", Style::new().fg(Color::Yellow))
            }
        });
        let mut policy = match &self.policy {
            Some(StatusPolicy::AllowAll) => Some(Span::styled("skipping permissions", warn)),
            Some(StatusPolicy::Named(name)) => Some(Span::styled(
                format!("policy: {}", label(name)),
                Style::new().fg(Color::Cyan),
            )),
            None => None,
        };
        let reserve = sandbox.as_ref().map_or(0, |s| s.width() + 3);
        if let Some(p) = &policy {
            let desired = display_width(&base) + p.width() + 3 + reserve;
            if desired > width && matches!(self.policy, Some(StatusPolicy::Named(_))) {
                policy = None;
            } else if desired > width {
                policy = Some(Span::styled("allow-all", warn));
            }
        }
        let badges = [policy, sandbox];
        let reserved: usize = badges.iter().flatten().map(|s| s.width() + 3).sum();
        if display_width(&base) + reserved > width && reserved + 4 <= width {
            if let Some((state, _)) = base.split_once(" · ") {
                base = state.to_string();
            }
            base = truncate_width(&base, width - reserved);
        }
        let mut line = Line::styled(truncate_width(&base, width), dim);
        for badge in badges.into_iter().flatten() {
            if line.width() + 3 + badge.width() <= width {
                line.push_span(Span::styled(" · ", dim));
                line.push_span(badge);
            }
        }
        line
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
    let width = usize::from(area.width);
    let mut line = status.left_line(width);
    if let Some(agent) = &status.agent {
        // When the default policy consumes the last few columns, prefer the
        // provider or remote host. Keep the role and sandbox state intact.
        let identity = agent.provider.as_deref().or(agent.machine.as_deref());
        if let Some(identity) = identity.filter(|_| {
            status.exit_hint.is_none() && status.api_status.is_none()
                && matches!(&status.policy, Some(StatusPolicy::Named(name)) if name == "default")
        }) {
            let need = display_width(&label(identity)).min(20) + 1;
            if line.width() + need > width {
                let mut compact = status.clone();
                compact.policy = None;
                let candidate = compact.left_line(width);
                if candidate.width() + 5 <= width {
                    line = candidate;
                }
            }
        }
        let room = width.saturating_sub(line.width() + 1);
        if room >= 4 {
            let text = agent.fit(room);
            let padding = width.saturating_sub(line.width() + display_width(&text));
            line.push_span(" ".repeat(padding));
            line.push_span(Span::styled(text, Style::default().fg(Color::Gray)));
        }
    }
    frame.render_widget(Paragraph::new(line), area);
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
                provider: None,
                context: None,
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
            api_status: None,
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
                provider: None,
                context: None,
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
            api_status: None,
        };
        assert_eq!(
            named.left_text(),
            "running · watching · policy: strict · sandboxed"
        );
        assert_eq!(named.right_text(), "codex · thinking: low");
        assert_eq!(
            named.left_line(34).to_string(),
            "running · watching · sandboxed"
        );
        assert_eq!(
            s.left_line(40).to_string(),
            "idle · allow-all · not sandboxed"
        );
    }

    #[test]
    fn compact_status_preserves_background_work_and_access() {
        let status=StatusState {
            session:SessionState::Background{controlling:true,count:1},
            sandboxed:Some(false),..Default::default()
        };
        for w in [34,48,80] {
            let text=status.left_line(w).to_string();
            assert!(text.contains("1 in background")&&text.contains("not sandboxed"), "{text}");
        }
    }

    #[test]
    fn status_fits_whole_settings_and_reports_usage_in_cells() {
        let agent = AgentStatus {
            harness: "claude-acp".into(),
            provider: Some("Offline".into()),
            model: Some("claude-haiku-5-5".into()),
            context: Some("52%".into()),
            thinking: Some("high".into()),
            mode: Some("計画".into()),
            speed: Some("fast".into()),
            machine: None,
        };
        for width in 0..160 {
            let fit = agent.fit(width);
            assert!(display_width(&fit) <= width, "{width}: {fit}");
            assert!(!fit.ends_with(':') && !fit.ends_with('·'), "{fit}");
        }
        assert_eq!(
            agent.fit(53),
            "claude-acp · Offline · claude-haiku-5-5 · 52% context"
        );
        assert_eq!(agent.fit(34), "claude-acp · Offline · 52% context");
        assert_eq!(agent.fit(32), "claude-acp · Offline · 52% ctx");
        assert_eq!(agent.fit(12), "Offline");
    }
}
