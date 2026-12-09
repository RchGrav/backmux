//! Drawing tool calls: the transcript line, and the rows of the live area
//! above the input (the plan, then the tool calls still running).

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::tools::{ToolLine, ToolStatus};
use super::turn::Turn;

/// The status mark and its color.
pub fn status_mark(status: ToolStatus) -> (&'static str, Color) {
    match status {
        ToolStatus::Pending => ("○", Color::DarkGray),
        ToolStatus::InProgress => ("◐", Color::Yellow),
        ToolStatus::Completed => ("✓", Color::Green),
        ToolStatus::Failed => ("✗", Color::Red),
    }
}

/// One tool call: mark, verb, title, and the location dimmed.
pub fn tool_line(t: &ToolLine) -> Line<'static> {
    let (mark, color) = status_mark(t.status);
    let mut spans = vec![Span::styled(format!("{mark} "), Style::default().fg(color))];
    if !t.verb.is_empty() {
        spans.push(Span::styled(format!("{} ", t.verb), Style::default().add_modifier(Modifier::BOLD)));
    }
    spans.push(Span::raw(t.title.clone()));
    if let Some(loc) = &t.location {
        spans.push(Span::styled(format!("  {loc}"), Style::default().fg(Color::DarkGray)));
    }
    Line::from(spans)
}

/// The live area's rows for the turn: the plan, then each tool call still
/// running with its folded output. Rows are cut to `width`.
pub fn turn_lines(turn: &Turn, width: usize) -> Vec<Line<'static>> {
    let dim = Style::default().fg(Color::DarkGray);
    let mut rows = turn.plan().lines(width);
    for call in turn.tools().running() {
        rows.push(cut_line(tool_line(&call.line()), width));
        for fold in call.fold_lines() {
            rows.push(Line::from(Span::styled(fold.chars().take(width).collect::<String>(), dim)));
        }
    }
    rows
}

/// `line` with its text cut to `width` characters.
fn cut_line(line: Line<'static>, width: usize) -> Line<'static> {
    let mut left = width;
    let spans = line
        .spans
        .into_iter()
        .filter_map(|s| {
            if left == 0 {
                return None;
            }
            let text: String = s.content.chars().take(left).collect();
            left -= text.chars().count();
            Some(Span::styled(text, s.style))
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

/// Wraps `text` at spaces into rows of at most `width` characters; a word
/// longer than a row is cut.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = Vec::new();
    for para in text.split('\n') {
        let mut row = String::new();
        for word in para.split(' ') {
            let mut word = word.to_string();
            loop {
                let len = row.chars().count();
                let wlen = word.chars().count();
                let need = if len == 0 { wlen } else { len + 1 + wlen };
                if need <= width {
                    if len > 0 {
                        row.push(' ');
                    }
                    row.push_str(&word);
                    break;
                }
                if len > 0 {
                    rows.push(std::mem::take(&mut row));
                    continue;
                }
                let head: String = word.chars().take(width).collect();
                word = word.chars().skip(width).collect();
                rows.push(head);
                if word.is_empty() {
                    break;
                }
            }
        }
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_live_area_shows_the_plan_then_running_tool_calls() {
        let mut t = Turn::default();
        t.plan_update(&json!({"entries": [{"content": "Look", "status": "in_progress"}]}));
        t.tool_call(&json!({"toolCallId": "a", "title": "src/main.rs", "kind": "read", "status": "in_progress",
            "locations": [{"path": "src/main.rs"}]}));
        let rows: Vec<String> = turn_lines(&t, 80).iter().map(|l| l.to_string()).collect();
        assert_eq!(rows, ["Plan", "  ◐ Look", "◐ Read src/main.rs  src/main.rs"]);
        let rows: Vec<String> = turn_lines(&t, 8).iter().map(|l| l.to_string()).collect();
        assert_eq!(rows[2], "◐ Read s");
    }

    #[test]
    fn wraps_at_spaces_and_cuts_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10), ["a", "b"]);
    }
}
