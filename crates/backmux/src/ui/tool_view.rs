//! Drawing tool calls, the live area above the input (plan, streaming text,
//! Ctrl-O panel), and the live working status line while an agent turn runs.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::input_wrap::{char_display_width, display_width, wrap_styled_lines};
use super::session::Session;
use super::session_stream::Live;
use super::tool_render::{grouped_tool_line, live_command_tail};
use super::tools::{ToolLine, ToolStatus};
use super::turn::Turn;

/// The status mark and its color.
pub fn status_mark(status: ToolStatus) -> (&'static str, Color) {
    match status {
        ToolStatus::Pending => ("○", Color::DarkGray),
        ToolStatus::Paused => ("Paused", Color::Yellow),
        ToolStatus::InProgress => ("◐", Color::Yellow),
        ToolStatus::Completed => ("✓", Color::Green),
        ToolStatus::Failed => ("✗", Color::Red),
        ToolStatus::Cancelled => ("⊘", Color::Yellow),
    }
}

/// One tool call: mark, verb, title, and the location dimmed.
pub fn tool_line(t: &ToolLine) -> Line<'static> {
    let (mark, color) = status_mark(t.status);
    let mut spans = vec![Span::styled(format!("{mark} "), Style::default().fg(color))];
    if !t.verb.is_empty() {
        spans.push(Span::styled(
            format!("{} ", t.verb),
            Style::default().add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::raw(t.title.clone()));
    if let Some(loc) = &t.location {
        spans.push(Span::styled(
            format!("  {loc}"),
            Style::default().fg(Color::DarkGray),
        ));
    }
    Line::from(spans)
}

/// The live area's rows for the turn: any accumulating completed group,
/// running tool calls (updating in place with a wrapped 5-line command tail for
/// running `execute` calls), and the active plan checklist. Every returned row
/// fits within `width` display columns.
pub fn turn_lines(turn: &Turn, width: usize) -> Vec<Line<'static>> {
    let w16 = u16::try_from(width.max(1)).unwrap_or(u16::MAX);
    let cwd = turn.tools().cwd();
    let home = turn.tools().home();
    let mut rows: Vec<Line<'static>> = Vec::new();
    let pending = turn.tools().pending_group();
    if pending.len() == 1 {
        let line = tool_line(&pending[0].line_for(cwd, home));
        rows.extend(wrap_styled_lines(&[line], w16));
    } else if pending.len() >= 2 {
        let line = tool_line(&grouped_tool_line(&pending[0].kind, pending.len()));
        rows.extend(wrap_styled_lines(&[line], w16));
    }
    for call in turn.tools().running() {
        let Some(summary) = call.visible_line(cwd, home) else { continue };
        let line = tool_line(&summary);
        rows.extend(wrap_styled_lines(&[line], w16));
        let tail = live_command_tail(call);
        rows.extend(wrap_styled_lines(&tail, w16));
    }
    rows.extend(turn.plan().lines(width));
    rows
}

/// Formats elapsed seconds as `0s`, `3s`, `1m 12s`, or `1h 2m 3s`.
pub fn format_elapsed(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m {}s", secs / 3600, (secs % 3600) / 60, secs % 60)
    }
}

/// Derives the current activity description for a running turn from ACP updates.
pub fn current_activity(session: &Session) -> String {
    if let Some(call) = session.turn().tools().running().iter().rev().find(|c| !c.hidden()) {
        return call.working_label();
    }
    if session.foreground.state() == Some("requires_action") {
        return "Action required".into();
    }
    session.stream.activity().to_owned()
}

/// Builds the live working status line shown directly above the top input rule
/// while a turn is actively running. Returns `None` when idle.
pub fn working_status_line(session: &Session, width: u16) -> Option<Line<'static>> {
    let elapsed = session.turn_elapsed()?;
    let perm_open = session.turn().permission_box().is_some();
    let shown_elapsed = if perm_open {
        session.turn().permission_elapsed().unwrap_or(elapsed)
    } else {
        elapsed
    };
    let secs_text = format_elapsed(shown_elapsed.as_secs());
    let stopping = session.is_cancelling();
    let activity = if stopping {
        "Stopping".to_string()
    } else if perm_open {
        "Waiting for permission".to_string()
    } else {
        current_activity(session)
    };
    let show_esc = session.controlling() && !perm_open && !stopping;
    Some(activity_line(&activity, &secs_text, show_esc, usize::from(width)))
}

fn activity_line(activity: &str, elapsed: &str, escape: bool, width: usize) -> Line<'static> {
    let time = format!(" · {elapsed}");
    let prefix = "◐ ";
    let choices: &[(&str, &str, &str)] = if escape {
        &[
            (prefix, time.as_str(), " · Esc to interrupt"),
            (prefix, time.as_str(), " · Esc stop"),
            ("", time.as_str(), " · Esc stop"),
            ("", "", " · Esc stop"),
            ("", "", " · Esc"),
        ]
    } else {
        &[(prefix, time.as_str(), ""), ("", time.as_str(), ""), (prefix, "", "")]
    };
    let room = |p: &str, t: &str, hint: &str| {
        width.saturating_sub(display_width(p) + display_width(t) + display_width(hint))
    };
    let need = display_width(activity).clamp(1,12);
    let (mark, time, hint) = choices.iter().copied()
        .find(|(p,t,h)| room(p,t,h) >= need)
        .unwrap_or(("", "", ""));
    let shown = truncate_to_width(activity, room(mark, time, hint));
    Line::from(vec![
        Span::styled(mark, Style::default().fg(Color::Yellow)),
        Span::styled(shown, Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        Span::styled(time.to_owned(), Style::default().fg(Color::DarkGray)),
        Span::styled(hint, Style::default().fg(Color::Gray)),
    ])
}

pub(super) fn truncate_to_width(text: &str, max_w: usize) -> String {
    if display_width(text) <= max_w {
        return text.to_string();
    }
    if max_w == 0 {
        return String::new();
    }
    if max_w == 1 {
        return "…".to_string();
    }
    let limit = max_w - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let cw = char_display_width(ch);
        if used + cw > limit {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// The rows above the working status line / input: running tool calls,
/// plan checklist, text still arriving, and any open permission box.
pub fn agent_panel_lines(
    session: &Session,
    width: u16,
) -> Vec<Line<'static>> {
    let dim = Style::default().fg(Color::DarkGray);
    let cols = usize::from(width.max(10));
    let mut rows = turn_lines(session.turn(), cols);
    rows.extend(session.detailed_transcript().live_terminal(width.max(1)));
    match session.live() {
        Some(Live::Agent(line)) => rows.extend(wrap_styled_lines(&[line], width.max(10))),
        Some(Live::Thought(folded)) => {
            rows.extend(
                wrap(&folded, cols)
                    .into_iter()
                    .map(|r| Line::from(Span::styled(r, dim))),
            );
        }
        None => {}
    }
    if let Some(b) = session.turn().permission_box() {
        rows.extend(b.lines(width));
    }
    for (idx, queued) in session.queued().iter().enumerate() {
        let first_line = queued.lines().next().unwrap_or(queued.as_str()).trim();
        let text = if idx == 0 {
            format!("> {first_line} (queued · Up to edit)")
        } else {
            format!("> {first_line} (queued)")
        };
        rows.push(Line::from(Span::styled(truncate_to_width(&text, cols), dim)));
    }
    rows
}

/// Wraps `text` at spaces into rows of at most `width` display columns; a word
/// longer than a row splits at character boundaries.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let max_w = width.max(1);
    let mut rows = Vec::new();
    for para in text.split('\n') {
        let mut row = String::new();
        let mut row_w = 0usize;
        for word in para.split(' ') {
            let mut rest = word;
            loop {
                let wlen = display_width(rest);
                let need = if row_w == 0 { wlen } else { row_w + 1 + wlen };
                if need <= max_w {
                    if row_w > 0 {
                        row.push(' ');
                        row_w += 1;
                    }
                    row.push_str(rest);
                    row_w += wlen;
                    break;
                }
                if row_w > 0 {
                    rows.push(std::mem::take(&mut row));
                    row_w = 0;
                    continue;
                }
                let mut take_bytes = 0usize;
                let mut taken_w = 0usize;
                for (idx, ch) in rest.char_indices() {
                    let cw = char_display_width(ch);
                    if taken_w > 0 && taken_w + cw > max_w {
                        break;
                    }
                    taken_w += cw;
                    take_bytes = idx + ch.len_utf8();
                }
                if take_bytes == 0 {
                    take_bytes = rest.chars().next().map_or(0, char::len_utf8);
                }
                rows.push(rest[..take_bytes].to_string());
                rest = &rest[take_bytes..];
                if rest.is_empty() {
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
    fn turn_lines_wraps_plan_entries_instead_of_truncating() {
        let mut t = Turn::default();
        t.plan_update(&json!({"entries": [{"content": "Inspect build output carefully", "status": "in_progress"}]}));
        let rows: Vec<String> = turn_lines(&t, 16).iter().map(|l| l.to_string()).collect();
        assert_eq!(rows[0], "Plan");
        let joined = rows[1..].join(" ");
        assert!(joined.contains("Inspect") && joined.contains("carefully"), "{rows:?}");
    }

    #[test]
    fn wraps_at_spaces_and_cuts_long_words() {
        assert_eq!(wrap("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\nb", 10), ["a", "b"]);
    }

    #[test]
    fn a_narrow_status_keeps_the_activity_and_never_clips_a_hint() {
        for w in 0..90 {
            for task in ["Working", "Waiting for permission", "Running 界 tests in a long folder"] {
                for escape in [false,true] {
                    let line=activity_line(task, "1h 2m 3s", escape, w).to_string();
                    assert!(display_width(&line)<=w,"width {w}: {line}");
                    if !escape { assert!(!line.contains("Esc")); }
                    if w>=12 { assert!(line.contains(task.chars().next().unwrap())); }
                }
            }
        }
        assert_eq!(activity_line("Working","1s",true,24).to_string(),"Working · 1s · Esc stop");
        assert!(activity_line("Working","2s",true,80).to_string().ends_with("2s · Esc to interrupt"));
    }

    #[test]
    fn format_elapsed_renders_seconds_minutes_and_hours() {
        assert_eq!(format_elapsed(0), "0s");
        assert_eq!(format_elapsed(3), "3s");
        assert_eq!(format_elapsed(72), "1m 12s");
        assert_eq!(format_elapsed(3665), "1h 1m 5s");
    }

    #[test]
    fn live_command_tail_and_pending_group_wrap_to_width_40() {
        let mut t = Turn::default();
        t.tool_call(&json!({"toolCallId": "r1", "title": "Read a.rs", "kind": "read", "status": "completed"}));
        t.tool_call(&json!({"toolCallId": "r2", "title": "Read b.rs", "kind": "read", "status": "completed"}));
        let live_group: Vec<String> = turn_lines(&t, 40).iter().map(ToString::to_string).collect();
        assert!(live_group.iter().any(|r| r.contains("Read 2 files")), "{live_group:?}");

        let long_out = "x".repeat(90);
        t.tool_call(&json!({
            "toolCallId": "e1", "title": "make", "kind": "execute", "status": "in_progress",
            "content": [{"type": "content", "content": {"type": "text", "text": long_out}}]
        }));
        let rows = turn_lines(&t, 40);
        assert!(rows.len() >= 3, "expected wrapped tail rows: {rows:?}");
        for row in &rows {
            assert!(display_width(&row.to_string()) <= 40, "row exceeded width 40: {row:?}");
        }
    }
}
