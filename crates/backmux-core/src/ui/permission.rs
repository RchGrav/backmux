//! The permission box: an agent's `session/request_permission`, which the
//! broker sends to the controller only.
//!
//! The box shows the tool call's kind and title, its command or location,
//! and the agent's options in the order given. Up, Down and Enter choose an
//! option, and so do the number keys 1-9. Esc rejects once: it chooses the
//! `reject_once` option when the agent offers one, else it answers
//! cancelled. The answer is the JSON-RPC response to the request.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::{json, Value};

use super::tools::{kind_verb, ToolCall};

/// One option of a permission request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermOption {
    pub id: String,
    pub name: String,
    /// allow_once, allow_always, reject_once, or reject_always.
    pub kind: String,
}

/// A key while the box is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermKey {
    Up,
    Down,
    Enter,
    Esc,
    /// A number key, 1-9.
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
    pub selected: usize,
}

impl PermissionBox {
    /// A box for the request `params`; `known` is the tool call as its
    /// earlier updates describe it, if any.
    pub fn new(request_id: Value, params: &Value, known: Option<&ToolCall>) -> Self {
        let mut tool = known.cloned().unwrap_or_else(|| ToolCall::from_update(&params["toolCall"]));
        tool.apply(&params["toolCall"]);
        let options = params["options"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| PermOption {
                id: o["optionId"].as_str().unwrap_or_default().to_string(),
                name: o["name"].as_str().unwrap_or_default().to_string(),
                kind: o["kind"].as_str().unwrap_or_default().to_string(),
            })
            .collect();
        Self { request_id, tool, options, selected: 0 }
    }

    /// Handles a key: `Some` with the answer when the key chooses one.
    pub fn key(&mut self, key: PermKey) -> Option<Answer> {
        let n = self.options.len();
        match key {
            PermKey::Up => self.selected = (self.selected + n.max(1) - 1) % n.max(1),
            PermKey::Down => self.selected = (self.selected + 1) % n.max(1),
            PermKey::Enter => {
                return Some(self.options.get(self.selected).cloned().map_or(Answer::Cancelled, Answer::Selected))
            }
            PermKey::Number(k) => return self.options.get(k.checked_sub(1)?).cloned().map(Answer::Selected),
            PermKey::Esc => return Some(self.reject()),
        }
        None
    }

    /// Esc's answer: the `reject_once` option if offered, else cancelled.
    pub fn reject(&self) -> Answer {
        self.options
            .iter()
            .find(|o| o.kind == "reject_once")
            .cloned()
            .map_or(Answer::Cancelled, Answer::Selected)
    }

    /// The JSON-RPC response that carries `answer`.
    pub fn response(&self, answer: &Answer) -> Value {
        json!({"jsonrpc": "2.0", "id": self.request_id, "result": {"outcome": answer.outcome()}})
    }

    /// The box's rows, each `width` columns wide.
    pub fn lines(&self, width: u16) -> Vec<Line<'static>> {
        let w = usize::from(width.max(20));
        let inner = w - 4;
        let frame = Style::default().fg(Color::Yellow);
        let edge = |left: &str, label: &str, right: &str| {
            let label: String = label.chars().take(w - 4).collect();
            let fill = w.saturating_sub(label.chars().count() + 3);
            Line::from(Span::styled(format!("{left}─{label}{}{right}", "─".repeat(fill)), frame))
        };
        let row = |spans: Vec<Span<'static>>| {
            let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            let mut all = vec![Span::styled("│ ", frame)];
            all.extend(spans);
            all.push(Span::raw(" ".repeat(inner.saturating_sub(used))));
            all.push(Span::styled(" │", frame));
            Line::from(all)
        };
        let fit = |s: &str| -> String {
            if s.chars().count() <= inner {
                s.to_string()
            } else {
                s.chars().take(inner - 1).chain(['…']).collect()
            }
        };
        let mut rows = vec![edge("╭", " Permission request ", "╮")];
        let head = format!("{} {}", kind_verb(&self.tool.kind), self.tool.title);
        rows.push(row(vec![Span::styled(fit(&head), Style::default().add_modifier(Modifier::BOLD))]));
        if let Some(subject) = self.tool.subject().filter(|s| *s != self.tool.title) {
            rows.push(row(vec![Span::styled(fit(&subject), Style::default().fg(Color::DarkGray))]));
        }
        for (i, o) in self.options.iter().enumerate() {
            let chosen = i == self.selected;
            let mark = if chosen { "▸ " } else { "  " };
            let number = if i < 9 { format!("{}. ", i + 1) } else { "   ".to_string() };
            let style = if chosen { Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD) } else { Style::default() };
            rows.push(row(vec![Span::styled(fit(&format!("{mark}{number}{}", o.name)), style)]));
        }
        rows.push(edge("╰", " Enter or 1-9 to choose · Esc to reject ", "╯"));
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
    fn numbers_choose_options_in_the_order_given() {
        let mut b = request(allow_reject());
        let Some(Answer::Selected(o)) = b.key(PermKey::Number(3)) else { panic!("no answer") };
        assert_eq!(o.id, "reject");
        assert_eq!(b.key(PermKey::Number(4)), None);
        assert_eq!(b.key(PermKey::Number(0)), None);
        let answer = b.key(PermKey::Number(1)).unwrap();
        assert_eq!(b.response(&answer), json!({"jsonrpc": "2.0", "id": 7,
            "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}}));
    }

    #[test]
    fn up_down_and_enter_choose_the_marked_option() {
        let mut b = request(allow_reject());
        assert_eq!(b.key(PermKey::Down), None);
        assert_eq!(b.key(PermKey::Up), None);
        assert_eq!(b.key(PermKey::Up), None);
        assert_eq!(b.selected, 2);
        assert!(matches!(b.key(PermKey::Enter), Some(Answer::Selected(o)) if o.id == "reject"));
    }

    #[test]
    fn esc_rejects_once_or_cancels() {
        let mut b = request(allow_reject());
        assert!(matches!(b.key(PermKey::Esc), Some(Answer::Selected(o)) if o.kind == "reject_once"));
        let mut b = request(json!([{"optionId": "a", "name": "Allow", "kind": "allow_once"},
            {"optionId": "n", "name": "Never", "kind": "reject_always"}]));
        let answer = b.key(PermKey::Esc).unwrap();
        assert_eq!(answer, Answer::Cancelled);
        assert_eq!(b.response(&answer)["result"]["outcome"], json!({"outcome": "cancelled"}));
    }

    #[test]
    fn the_box_shows_the_command_and_every_option() {
        let b = request(allow_reject());
        let rows: Vec<String> = b.lines(50).iter().map(|l| l.to_string()).collect();
        assert!(rows.iter().all(|r| r.chars().count() == 50), "{rows:#?}");
        assert!(rows[0].starts_with("╭─ Permission request ─"));
        assert!(rows[1].contains("Run rm -rf build"));
        assert!(rows[2].contains("▸ 1. Allow once"));
        assert!(rows[4].contains("  3. Reject"));
        assert!(rows[5].contains("Esc to reject"));
    }
}
