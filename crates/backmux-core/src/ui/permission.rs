//! The permission box: an agent's `session/request_permission`, which the
//! broker sends to the controller only.
//!
//! The box renders above the input box while the input box keeps focus.
//! Alt+1 through Alt+9 choose an option. Alt+0 dismisses a v2 request.
//! Plain digits, Enter and Esc never approve a request.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::{json, Value};

use super::{
    format_ui::sanitize_agent_text,
    input_wrap::display_width,
    tools::{kind_verb, ToolCall},
};

/// One option of a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermOption {
    pub id: String,
    pub name: String,
    /// allow_once, allow_always, reject_once, or reject_always.
    pub kind: String,
}

/// An explicit permission-box shortcut (`Alt+1` through `Alt+9`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermKey {
    /// A 1-based option index from `Alt+1`..`Alt+9`.
    Number(usize),
}

/// The answer to a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Selected(PermOption),
    Cancelled,
}

impl Answer {
    /// The request's `outcome`.
    pub fn outcome(&self) -> Value {
        match self {
            Answer::Selected(o) => json!({"outcome": "selected", "optionId": o.id}),
            Answer::Cancelled => json!({"outcome": "cancelled"}),
        }
    }

    /// The answer in words, for the transcript.
    pub fn describe(&self) -> String {
        match self {
            Answer::Selected(o) => o.name.clone(),
            Answer::Cancelled => "cancelled".to_string(),
        }
    }
}

/// An open permission request.
#[derive(Debug, Clone)]
pub struct PermissionBox {
    /// The broker's ID of the request, which the response repeats.
    pub request_id: Value,
    pub tool: ToolCall,
    pub options: Vec<PermOption>,
    pub allow_dismiss: bool,
    pub origin: Option<String>,
    title: Option<String>,
    description: Option<String>,
    cwd: Option<String>,
}

impl PermissionBox {
    /// A box for the request `params`; `known` is the tool call as its
    /// earlier updates describe it, if any.
    pub fn new(request_id: Value, params: &Value, known: Option<&ToolCall>) -> Self {
        let call = crate::acp::activity::permission_call(params);
        let mut tool = known
            .cloned()
            .unwrap_or_else(|| ToolCall::from_update(&call));
        if known.is_some() {
            tool.apply(&call);
        }
        let options = params["options"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| PermOption {
                id: o["optionId"].as_str().unwrap_or_default().to_string(),
                name: super::format_ui::sanitize_agent_text(o["name"].as_str().unwrap_or_default()),
                kind: o["kind"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        Self {
            request_id,
            tool,
            options,
            allow_dismiss: false,
            origin: None,
            title: params["title"].as_str().map(sanitize_agent_text),
            description: params["description"].as_str().map(sanitize_agent_text),
            cwd: params["subject"]["cwd"].as_str().map(sanitize_agent_text),
        }
    }

    /// Handles an `Alt+1`..`Alt+9` choice: `Some` when the option exists.
    pub fn key(&mut self, key: PermKey) -> Option<Answer> {
        match key {
            PermKey::Number(0) if self.allow_dismiss => Some(Answer::Cancelled),
            PermKey::Number(k) => self
                .options
                .get(k.checked_sub(1)?)
                .cloned()
                .map(Answer::Selected),
        }
    }

    /// The JSON-RPC response that carries `answer`.
    pub fn response(&self, answer: &Answer) -> Value {
        json!({"jsonrpc": "2.0", "id": self.request_id, "result": {"outcome": answer.outcome()}})
    }

    /// The box's rows, each `width` columns wide.
    pub fn lines(&self, width: u16) -> Vec<Line<'static>> {
        let w = usize::from(width.max(5));
        let inner = w - 4;
        let frame = Style::default().fg(Color::Yellow);
        let edge = |left: &str, label: &str, right: &str| {
            let label = super::tool_view::truncate_to_width(label, w - 3);
            let fill = w.saturating_sub(display_width(&label) + 3);
            Line::from(Span::styled(
                format!("{left}─{label}{}{right}", "─".repeat(fill)),
                frame,
            ))
        };
        let row = |spans: Vec<Span<'static>>| {
            let used: usize = spans.iter().map(|s| display_width(&s.content)).sum();
            let mut all = vec![Span::styled("│ ", frame)];
            all.extend(spans);
            all.push(Span::raw(" ".repeat(inner.saturating_sub(used))));
            all.push(Span::styled(" │", frame));
            Line::from(all)
        };
        let fit = |s: &str| super::tool_view::truncate_to_width(&s.replace('\n', " "), inner);
        let mut rows = vec![edge("╭", " Permission request ", "╮")];
        let mut detail = |text: &str, style: Style| {
            for part in super::tool_view::wrap(text, inner) {
                rows.push(row(vec![Span::styled(fit(&part), style)]));
            }
        };
        let strong = Style::default().add_modifier(Modifier::BOLD);
        let dim = Style::default().fg(Color::DarkGray);
        if let Some(origin) = &self.origin {
            detail(origin, frame);
        }
        if let Some(title) = &self.title {
            detail(title, strong);
        }
        if let Some(desc) = &self.description {
            detail(desc, dim);
        }
        if self.title.is_none() || self.tool.title != "tool call" {
            let line = self.tool.line();
            let head = if line.verb.is_empty() {
                line.title
            } else {
                format!("{} {}", kind_verb(&self.tool.kind), line.title)
            };
            detail(&head, strong);
        }
        if let Some(subject) = self.tool.subject().filter(|s| *s != self.tool.title) {
            detail(&subject, dim);
        }
        if let Some(cwd) = &self.cwd {
            detail(cwd, dim);
        }
        for (i, o) in self.options.iter().enumerate() {
            let number = if i < 9 {
                format!("  Alt+{}  ", i + 1)
            } else {
                "         ".to_string()
            };
            let style = Style::default().fg(Color::Cyan);
            rows.push(row(vec![Span::styled(
                fit(&format!("{number}{}", o.name)),
                style,
            )]));
        }
        let hint = if self.allow_dismiss {
            " Alt+0 Dismiss "
        } else {
            " Alt+1 to Alt+9 to choose "
        };
        rows.push(edge("╰", hint, "╯"));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(options: Value) -> PermissionBox {
        let params = json!({"sessionId": "s", "toolCall": {"toolCallId": "t2", "title": "rm -rf build",
            "kind": "execute", "rawInput": {"command": "rm -rf build"}}, "options": options});
        PermissionBox::new(json!(7), &params, None)
    }

    fn allow_reject() -> Value {
        json!([
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
            {"optionId": "reject", "name": "Reject", "kind": "reject_once"}
        ])
    }

    #[test]
    fn alt_numbers_choose_options_in_the_order_given() {
        let mut b = request(allow_reject());
        let Some(Answer::Selected(o)) = b.key(PermKey::Number(3)) else {
            panic!("no answer");
        };
        assert_eq!(o.id, "reject");
        assert_eq!(b.key(PermKey::Number(4)), None);
        assert_eq!(b.key(PermKey::Number(0)), None);
        let answer = b.key(PermKey::Number(1)).unwrap();
        assert_eq!(
            b.response(&answer),
            json!({"jsonrpc": "2.0", "id": 7,
                "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}})
        );
    }

    #[test]
    fn the_box_shows_the_command_options_and_alt_hint() {
        let b = request(allow_reject());
        let rows: Vec<String> = b.lines(50).iter().map(|l| l.to_string()).collect();
        assert!(rows.iter().all(|r| r.chars().count() == 50), "{rows:#?}");
        assert!(rows[0].starts_with("╭─ Permission request ─"));
        assert!(rows[1].contains("Run rm -rf build"));
        assert!(rows[2].contains("Alt+1  Allow once"));
        assert!(rows[4].contains("Alt+3  Reject"));
        assert!(rows[5].contains("Alt+1 to Alt+9 to choose"));
        assert!(!rows[5].contains("Esc"));
        assert!(!rows[5].contains("click"));
    }
}
