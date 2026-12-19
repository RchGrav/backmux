//! Rendering helpers for tool calls: live 5-line command tail, 3-line
//! completion collapse, inline edit diffs (up to 12 lines), and grouped
//! consecutive tool-call summaries.

use std::path::Path;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::commands::TranscriptEntry;
use super::diff::LineKind;
use super::diff_files::ChangedFile;
use super::format_ui::{delivery_lines, format_display_path, sanitize_agent_text};
use super::tools::{ToolCall, ToolLine, ToolStatus};

/// Maximum live tail lines shown above the input while a command runs.
pub const LIVE_CMD_TAIL_LINES: usize = 5;
/// Maximum output lines shown inline before collapsing (never hides just 1 line).
pub const COLLAPSE_HEAD_LINES: usize = 3;
/// Maximum inline diff lines shown in the transcript before `(Ctrl-G)` overflow.
pub const INLINE_DIFF_MAX_LINES: usize = 12;

/// Returns the last `LIVE_CMD_TAIL_LINES` non-empty-trailing lines of a running
/// `execute` tool call for the live area above the input.
pub fn live_command_tail(call: &ToolCall) -> Vec<Line<'static>> {
    if call.activity.is_some() || call.kind != "execute" {
        return Vec::new();
    }
    // ToolCall already sanitized the text, even across chunk boundaries.
    // Walk back only as far as the lines visible above the input.
    let mut tail: Vec<_> = call.content.iter().rev()
        .filter(|c| c["type"]=="content")
        .filter_map(|c| c["content"]["text"].as_str())
        .flat_map(|text| text.lines().rev())
        .take(LIVE_CMD_TAIL_LINES)
        .map(|s| Line::from(Span::styled(format!("  {s}"), Style::default().fg(Color::DarkGray))))
        .collect();
    tail.reverse();
    tail
}

/// Builds the transcript entries for a single finished tool call:
/// - tool header line (with clean cwd/`~` paths),
/// - delivery status, queue position and any broker or pane details,
/// - inline diff lines (up to 12 lines + `… +N lines (Ctrl-G)`),
/// - first 3 lines of text output + `… +N lines (Ctrl-O)` when > 4 lines.
pub fn finished_tool_entries(
    call: &ToolCall,
    cwd: Option<&Path>,
    home: Option<&Path>,
) -> Vec<TranscriptEntry> {
    let Some(line) = call.visible_line(cwd, home) else { return Vec::new() };
    let mut out = vec![TranscriptEntry::Tool(line)];
    if call.activity.is_some() {
        if !call.operation_failed && call.status == ToolStatus::Completed
            && (call.title.contains("backmux_msg") || call.title.contains("backmux_delegate")
                || call.title.contains("backmux_call"))
        {
            let text = collect_text_lines(&call.content);
            let refs = text.iter().map(String::as_str).collect::<Vec<_>>();
            if let Some(lines) = delivery_lines(&call.title, &refs) {
                out.extend(lines.into_iter().map(|s| TranscriptEntry::Dim(format!("  {s}"))));
            }
        }
        for item in call.content.iter().filter(|c| c["type"] == "diff") {
            out.extend(inline_diff_entries(item, cwd, home));
        }
        return out;
    }
    let text_lines = collect_text_lines(&call.content);
    let refs: Vec<&str> = text_lines.iter().map(String::as_str).collect();
    if let Some(messages) = delivery_lines(&call.title, &refs) {
        for msg in messages {
            out.push(TranscriptEntry::Dim(format!("  {msg}")));
        }
    } else if !refs.is_empty() {
        let preview = strip_command_preamble(&refs);
        // Never hide a single line behind "… +1 line (Ctrl-O)".
        if preview.len() <= COLLAPSE_HEAD_LINES + 1 {
            for line in preview {
                out.push(TranscriptEntry::Dim(format!("  {line}")));
            }
        } else {
            for line in &preview[..COLLAPSE_HEAD_LINES] {
                out.push(TranscriptEntry::Dim(format!("  {line}")));
            }
            let more = preview.len() - COLLAPSE_HEAD_LINES;
            out.push(TranscriptEntry::Dim(format!("  … +{more} lines (Ctrl-O)")));
        }
    }
    for c in &call.content {
        match c["type"].as_str() {
            Some("diff") => out.extend(inline_diff_entries(c, cwd, home)),
            Some("session") => {
                let sid = sanitize_agent_text(c["sessionId"].as_str().unwrap_or("?"));
                out.push(TranscriptEntry::Dim(format!("  Session {sid}")));
            }
            Some("terminal") => {
                let tid = sanitize_agent_text(c["terminalId"].as_str().unwrap_or("?"));
                out.push(TranscriptEntry::Dim(format!("  ⎿ terminal {tid}")));
            }
            Some("content") if c["content"]["text"].is_null() => {
                let kind = sanitize_agent_text(c["content"]["type"].as_str().unwrap_or("content"));
                out.push(TranscriptEntry::Dim(format!("  ⎿ [{kind}]")));
            }
            _ => {}
        }
    }
    out
}

/// Builds inline diff transcript entries: summary line (`  ⎿ +A −R path`) plus
/// up to `INLINE_DIFF_MAX_LINES` colored diff lines with line numbers, and
/// `  … +N lines (Ctrl-G)` when more lines exist.
pub fn inline_diff_entries(
    c: &Value,
    cwd: Option<&Path>,
    home: Option<&Path>,
) -> Vec<TranscriptEntry> {
    let mut out = vec![];
    let files = ChangedFile::content(c);
    for file in files.iter().take(INLINE_DIFF_MAX_LINES) {
        let display = cwd.map(|base| format_display_path(&file.path, base, home));
        let summary = file.summary_at(display.as_deref().unwrap_or(&file.path));
        out.push(TranscriptEntry::Dim(format!("  ⎿ {summary}")));
        if files.len() == 1 {
            out.extend(inline_hunks(&file.diff));
        }
    }
    if files.len() > INLINE_DIFF_MAX_LINES {
        let more = files.len() - INLINE_DIFF_MAX_LINES;
        out.push(TranscriptEntry::Dim(format!("  … {more} more files (Ctrl-G)")));
    }
    out
}

fn inline_hunks(d: &super::diff::FileDiff) -> Vec<TranscriptEntry> {
    let mut out = vec![];
    let all_lines: Vec<_> = d.hunks.iter().flat_map(|h| h.lines.iter()).collect();
    if all_lines.is_empty() {
        return out;
    }

    let max_num = all_lines
        .iter()
        .filter_map(|l| l.old.max(l.new))
        .max()
        .unwrap_or(1);
    let num_w = max_num.to_string().len();
    let dim = Style::default().fg(Color::DarkGray);
    let selected = select_balanced_diff_lines(&all_lines, INLINE_DIFF_MAX_LINES);
    for l in &selected {
        let num_str = match l.kind {
            LineKind::Removed => l.old.map_or_else(|| " ".repeat(num_w), |n| format!("{n:>num_w$}")),
            LineKind::Added | LineKind::Context => {
                l.new.or(l.old).map_or_else(|| " ".repeat(num_w), |n| format!("{n:>num_w$}"))
            }
        };
        let (sign, style) = match l.kind {
            LineKind::Context => (" ", dim),
            LineKind::Added => ("+", Style::default().fg(Color::Green)),
            LineKind::Removed => ("-", Style::default().fg(Color::Red)),
        };
        let text = sanitize_agent_text(&l.text);
        out.push(TranscriptEntry::Styled(Line::from(vec![
            Span::styled(format!("  {num_str} "), dim),
            Span::styled(format!("{sign} {text}"), style),
        ])));
    }
    if all_lines.len() > selected.len() {
        let more = all_lines.len() - selected.len();
        let noun = if more == 1 { "line" } else { "lines" };
        out.push(TranscriptEntry::Dim(format!(
            "  … +{more} {noun} (Ctrl-G)"
        )));
    }
    out
}

/// Skips harness command wrapper boilerplate (`Command exited with code N.`,
/// blank line, `Command output:`) when selecting folded preview lines so the
/// user sees actual command output instead of wrapper lines.
fn strip_command_preamble<'a>(lines: &'a [&'a str]) -> &'a [&'a str] {
    let mut i = 0usize;
    if lines
        .first()
        .is_some_and(|l| l.trim().starts_with("Command exited with code "))
    {
        i += 1;
        while i < lines.len() && lines[i].trim().is_empty() {
            i += 1;
        }
        if lines
            .get(i)
            .is_some_and(|l| l.trim().eq_ignore_ascii_case("Command output:"))
        {
            i += 1;
            while i < lines.len() && lines[i].trim().is_empty() {
                i += 1;
            }
        }
    }
    if i < lines.len() {
        &lines[i..]
    } else {
        lines
    }
}

/// Selects up to `limit` diff lines for inline preview. When a large
/// replacement has both removals and additions and the first `limit` lines
/// would omit additions, splits the budget (up to `limit/2` removals + up to
/// `limit/2` additions) so both sides are visible.
fn select_balanced_diff_lines<'a>(
    all: &[&'a super::diff::DiffLine],
    limit: usize,
) -> Vec<&'a super::diff::DiffLine> {
    if all.len() <= limit {
        return all.to_vec();
    }
    let head = &all[..limit];
    let head_has_added = head.iter().any(|l| l.kind == LineKind::Added);
    let head_has_removed = head.iter().any(|l| l.kind == LineKind::Removed);
    let first_added = all.iter().position(|l| l.kind == LineKind::Added);
    if head_has_removed && !head_has_added {
        if let Some(add_pos) = first_added {
            let half = limit / 2;
            let take_before = half.min(add_pos);
            let take_after = (limit - take_before).min(all.len() - add_pos);
            let mut out = Vec::with_capacity(take_before + take_after);
            out.extend_from_slice(&all[..take_before]);
            out.extend_from_slice(&all[add_pos..add_pos + take_after]);
            return out;
        }
    }
    head.to_vec()
}

/// Returns the summary `ToolLine` for 2+ consecutive completed tool calls of
/// the same kind (e.g. `✓ Read 30 files`).
pub fn grouped_tool_line(kind: &str, count: usize) -> ToolLine {
    let label = match kind {
        "read" => format!("Read {count} files"),
        "search" => format!("Searched {count} places"),
        _ => format!("Ran {count} tool calls"),
    };
    ToolLine {
        status: ToolStatus::Completed,
        verb: String::new(),
        title: label,
        location: None,
    }
}

/// Returns a single grouped summary entry for 2+ consecutive completed tool
/// calls of the same kind (e.g. `✓ Read 30 files`).
pub fn grouped_tool_entry(kind: &str, count: usize) -> TranscriptEntry {
    TranscriptEntry::Tool(grouped_tool_line(kind, count))
}

/// True if `call` contains any ACP `diff` content item.
pub fn has_diff_content(call: &ToolCall) -> bool {
    call.content.iter().any(|c| c["type"].as_str() == Some("diff"))
}

/// Collects all sanitized text lines from `content` items of type `"content"`.
pub fn collect_text_lines(content: &[Value]) -> Vec<String> {
    content
        .iter()
        .filter(|c| c["type"] == "content")
        .filter_map(|c| c["content"]["text"].as_str())
        .flat_map(|t| {
            let clean = sanitize_agent_text(t);
            clean.lines().map(str::to_string).collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_tail_keeps_last_five_lines_for_execute() {
        let text = (1..=10).map(|i| format!("line-{i}")).collect::<Vec<_>>().join("\n");
        let call = ToolCall::from_update(&json!({
            "toolCallId": "c1", "title": "make", "kind": "execute", "status": "in_progress",
            "content": [{"type": "content", "content": {"type": "text", "text": text}}]
        }));
        let tail: Vec<String> = live_command_tail(&call).iter().map(ToString::to_string).collect();
        assert_eq!(tail, ["  line-6", "  line-7", "  line-8", "  line-9", "  line-10"]);
    }

    #[test]
    fn finished_command_collapses_after_three_lines() {
        let text = (1..=10).map(|i| format!("out-{i}")).collect::<Vec<_>>().join("\n");
        let call = ToolCall::from_update(&json!({
            "toolCallId": "c1", "title": "make", "kind": "execute", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": text}}]
        }));
        let entries = finished_tool_entries(&call, None, None);
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[1], TranscriptEntry::Dim("  out-1".into()));
        assert_eq!(entries[3], TranscriptEntry::Dim("  out-3".into()));
        assert_eq!(entries[4], TranscriptEntry::Dim("  … +7 lines (Ctrl-O)".into()));
    }

    #[test]
    fn backmux_msg_result_renders_concisely() {
        let call = ToolCall::from_update(&json!({
            "toolCallId": "m1", "title": "backmux_msg", "kind": "other", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "{\"status\":\"sent\"}"}}]
        }));
        let entries = finished_tool_entries(&call, None, None);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1], TranscriptEntry::Dim("  Message sent.".into()));
    }

    #[test]
    fn four_line_output_is_not_collapsed_and_preamble_is_skipped() {
        let four = "a\nb\nc\nd";
        let call = ToolCall::from_update(&json!({
            "toolCallId": "c2", "title": "run", "kind": "execute", "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": four}}]
        }));
        let entries = finished_tool_entries(&call, None, None);
        assert_eq!(entries.len(), 5, "4 lines must all show without +1 line fold: {entries:?}");

        let wrapped = "Command exited with code 1.\n\nCommand output:\nerror: failed\nline 2\nline 3\nline 4\nline 5";
        let call2 = ToolCall::from_update(&json!({
            "toolCallId": "c3", "title": "run", "kind": "execute", "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": wrapped}}]
        }));
        let entries2 = finished_tool_entries(&call2, None, None);
        assert_eq!(entries2[1], TranscriptEntry::Dim("  error: failed".into()));
        assert_eq!(entries2[4], TranscriptEntry::Dim("  … +2 lines (Ctrl-O)".into()));
    }

    #[test]
    fn inline_diff_balances_removals_and_additions_within_twelve_lines() {
        let old = (1..=15).map(|i| format!("old {i}\n")).collect::<String>();
        let new = (1..=15).map(|i| format!("new {i}\n")).collect::<String>();
        let entries = inline_diff_entries(
            &json!({"type": "diff", "path": "a.rs", "oldText": old, "newText": new}),
            None,
            None,
        );
        // 1 summary + 6 removed + 6 added + 1 overflow hint = 14
        assert_eq!(entries.len(), 14);
        assert_eq!(entries[0], TranscriptEntry::Dim("  ⎿ +15 −15 a.rs".into()));
        let rendered: Vec<String> = entries[1..13]
            .iter()
            .filter_map(|e| match e {
                TranscriptEntry::Styled(l) => Some(l.to_string()),
                _ => None,
            })
            .collect();
        assert!(rendered.iter().any(|l| l.contains("- old 1")));
        assert!(rendered.iter().any(|l| l.contains("+ new 1")));
        assert_eq!(entries[13], TranscriptEntry::Dim("  … +18 lines (Ctrl-G)".into()));
    }
}
