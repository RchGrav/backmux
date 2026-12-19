//! Full detailed transcript view opened by `Ctrl-O`.
//!
//! Records every user prompt, full agent reasoning, full agent message, and
//! tool details or Backmux action summaries in chronological order for the
//! session (both live and replayed). When opened with `Ctrl-O`, renders a
//! scrollable full-height view above the footer and returns cleanly on
//! `Ctrl-O` or `Esc`.

use std::io;
use std::time::Duration;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Terminal;
use serde_json::Value;

use super::agent_pane::AgentPane;
use super::commands::TranscriptEntry;
use super::format_ui::{parse_backmux_msg, sanitize_agent_text};
use super::tool_view::{tool_line, wrap};
use super::tools::{ToolCall, ToolLine};
use super::wakeup::Wakeup;

/// One chronological item in the session's detailed transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailItem {
    UserPrompt { text: String, from_msg: bool },
    Reasoning(String),
    AgentMessage(String),
    Terminal(Box<super::terminal_updates::TerminalOutput>),
    Activity { label: String, text: String },
    ToolCall {
        id: String,
        line: ToolLine,
        input: String,
        output: String,
    },
}

/// Chronological full-detail record of an agent session (live and replayed).
#[derive(Debug, Default, Clone)]
pub struct DetailedTranscript {
    pub(super) items: Vec<DetailItem>,
    pub(super) messages: super::session_messages::Messages,
    pub(super) plans: std::collections::HashMap<(String, String), usize>,
    pub(super) terminals: super::terminal_updates::Terminals,
    tools: std::collections::HashMap<(String, String), usize>,
}

impl DetailedTranscript {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Clears all recorded transcript items when starting a fresh session.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn items(&self) -> &[DetailItem] {
        &self.items
    }

    /// Records a prompt submitted by this pane.
    pub fn push_user_prompt(&mut self, text: &str) {
        let trimmed = text.trim_end();
        if !trimmed.is_empty() {
            self.items.push(DetailItem::UserPrompt {
                text: trimmed.to_string(),
                from_msg: false,
            });
        }
    }

    /// Appends a replayed, peer, or `backmux msg` `user_message_chunk`, coalescing consecutive chunks.
    pub fn append_user_chunk(&mut self, text: &str, from_msg: bool) {
        if text.is_empty() {
            return;
        }
        if let Some(DetailItem::UserPrompt { text: prev, from_msg: prev_flag }) = self.items.last_mut() {
            prev.push_str(text);
            *prev_flag |= from_msg;
        } else {
            self.items.push(DetailItem::UserPrompt {
                text: text.to_string(),
                from_msg,
            });
        }
    }

    /// Appends full reasoning text (`agent_thought_chunk`), coalescing consecutive chunks.
    pub fn append_thought_chunk(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(DetailItem::Reasoning(prev)) = self.items.last_mut() {
            prev.push_str(text);
        } else {
            self.items.push(DetailItem::Reasoning(text.to_string()));
        }
    }

    /// Appends full agent message text (`agent_message_chunk`), coalescing consecutive chunks.
    pub fn append_agent_chunk(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some(DetailItem::AgentMessage(prev)) = self.items.last_mut() {
            prev.push_str(text);
        } else {
            self.items.push(DetailItem::AgentMessage(text.to_string()));
        }
    }

    /// Some v1 agents reuse a call ID in a later turn.
    pub(super) fn start_tool(&mut self, id: &str) {
        self.tools.remove(&(String::new(),id.to_string()));
    }

    /// Inserts or updates a tool call with its latest visible details.
    pub fn upsert_tool(&mut self, call: &ToolCall) {
        self.session_tool("", call, call.visible_line(None, None));
    }

    /// Inserts or updates a tool call using a pre-formatted `ToolLine`.
    pub fn upsert_tool_with_line(&mut self, call: &ToolCall, line: ToolLine) {
        self.session_tool("", call, Some(line));
    }

    pub(super) fn session_tool(&mut self, sid: &str, call: &ToolCall, line: Option<ToolLine>) {
        let key=(sid.to_string(),call.id.clone());
        let position = self.tools.get(&key).copied();
        // An adapter can supply the command in a later update. Clear a
        // provisional entry without shifting the indices for other events.
        let Some(line) = line else {
            if let Some(index) = position {
                self.items[index] = DetailItem::Activity { label: String::new(), text: String::new() };
            }
            return;
        };
        if call.activity.is_some() {
            let item = DetailItem::ToolCall {
                id: call.id.clone(), line, input: String::new(), output: String::new(),
            };
            if let Some(index) = position {
                self.items[index] = item;
            } else {
                self.tools.insert(key, self.items.len());
                self.items.push(item);
            }
            return;
        }
        if let Some(DetailItem::ToolCall {output,..}) = position.map(|i| &mut self.items[i]) {
            if let Some((text, newline)) = call.appended_text() {
                if newline { output.push('\n'); }
                output.push_str(text);
                return;
            }
        }
        let input = sanitize_agent_text(&format_tool_input(&call.raw_input));
        let output = sanitize_agent_text(&call.output_text());
        if let Some(index) = position {
            self.items[index] = DetailItem::ToolCall {id:call.id.clone(),line,input,output};
            return;
        }
        if !call.id.is_empty() {
            self.tools.insert(key, self.items.len());
        }
        self.items.push(DetailItem::ToolCall {
            id: call.id.clone(),
            line,
            input,
            output,
        });
    }

    /// Renders every session item in order, wrapped to `width` columns.
    pub fn render_lines(&self, width: usize) -> Vec<Line<'static>> {
        let cols = width.max(10);
        let dim = Style::default().fg(Color::DarkGray);
        let label_style = Style::default().fg(Color::Cyan);
        let mut out = Vec::new();

        for item in &self.items {
            match item {
                DetailItem::Terminal(output) if output.hidden() => continue,
                DetailItem::UserPrompt {text, ..} | DetailItem::Reasoning(text)
                | DetailItem::AgentMessage(text) | DetailItem::Activity {text, ..} if text.is_empty() => continue,
                _ => {}
            }
            if !out.is_empty() {
                out.push(Line::from(""));
            }
            match item {
                DetailItem::UserPrompt { text, from_msg } => {
                    let clean = sanitize_agent_text(text.trim_end());
                    if let Some((sender, body)) = (*from_msg).then(|| parse_backmux_msg(&clean)).flatten() {
                        out.push(Line::from(Span::styled(format!("Message from {sender}"), dim)));
                        for part in wrap(body, cols) {
                            out.push(Line::from(part));
                        }
                    } else {
                        let row_st = super::screen::user_turn_style();
                        let lead_st = row_st.add_modifier(Modifier::BOLD);
                        let body_w = cols.saturating_sub(2).max(1);
                        for (i, part) in wrap(&clean, body_w).into_iter().enumerate() {
                            let prefix = if i == 0 { "> " } else { "  " };
                            let used = 2 + super::input_wrap::display_width(&part);
                            let pad = " ".repeat(cols.saturating_sub(used));
                            out.push(
                                Line::from(vec![
                                    Span::styled(prefix, lead_st),
                                    Span::styled(format!("{part}{pad}"), row_st),
                                ])
                                .style(row_st),
                            );
                        }
                    }
                }
                DetailItem::Terminal(display) => out.extend(display.lines(cols as u16)),
                DetailItem::Activity { label, text } => {
                    out.push(Line::from(Span::styled(sanitize_agent_text(label), label_style)));
                    for part in wrap(&sanitize_agent_text(text.trim_end()), cols) {
                        out.push(Line::from(part));
                    }
                }
                DetailItem::Reasoning(text) => {
                    out.push(Line::from(Span::styled("Reasoning", label_style)));
                    let body_w = cols.saturating_sub(2).max(1);
                    for part in wrap(&sanitize_agent_text(text.trim_end()), body_w) {
                        out.push(Line::from(Span::styled(format!("  {part}"), dim)));
                    }
                }
                DetailItem::AgentMessage(text) => {
                    let mut md = super::markdown::MarkdownStream::default();
                    md.set_width(cols as u16);
                    let mut md_lines = Vec::new();
                    for raw_line in sanitize_agent_text(text.trim_end()).split('\n') {
                        md_lines.extend(md.push_line(raw_line));
                    }
                    md_lines.extend(md.finish());
                    out.extend(super::input_wrap::wrap_styled_lines(&md_lines, cols as u16));
                }
                DetailItem::ToolCall {
                    line,
                    input,
                    output,
                    ..
                } => {
                    out.push(tool_line(line));
                    if !input.is_empty() {
                        out.push(Line::from(Span::styled("  input:", label_style)));
                        let body_w = cols.saturating_sub(4).max(1);
                        for part in wrap(input, body_w) {
                            out.push(Line::from(Span::styled(format!("    {part}"), dim)));
                        }
                    }
                    if !output.is_empty() {
                        out.push(Line::from(Span::styled("  output:", label_style)));
                        let body_w = cols.saturating_sub(4).max(1);
                        for part in wrap(output, body_w) {
                            out.push(Line::from(Span::styled(format!("    {part}"), dim)));
                        }
                    }
                }
            }
        }
        out
    }
}

fn format_tool_input(raw: &Value) -> String {
    match raw {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Object(map) if map.is_empty() => String::new(),
        Value::Object(map) if map.len() == 1 && map.contains_key("command") => match &map["command"] {
            Value::String(s) => s.clone(),
            Value::Array(parts) => parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            other => serde_json::to_string_pretty(other).unwrap_or_default(),
        },
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// Interactive scroll state for the `Ctrl-O` detailed transcript overlay.
#[derive(Debug, Default)]
pub struct TranscriptView {
    open: bool,
    /// Top row offset; `None` means pinned to the bottom (newest lines).
    scroll: Option<usize>,
}

impl TranscriptView {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
        self.scroll = None;
    }

    pub fn close(&mut self) -> bool {
        self.scroll = None;
        std::mem::replace(&mut self.open, false)
    }

    /// Handles navigation and close keys while the detailed transcript is open.
    pub fn handle_key(&mut self, key: KeyEvent, total_lines: usize, visible_rows: usize) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let page = visible_rows.saturating_sub(1).max(1);
        let max_scroll = total_lines.saturating_sub(visible_rows);
        let current = self.scroll.map_or(max_scroll, |s| s.min(max_scroll));
        match key.code {
            KeyCode::Esc => {
                self.close();
            }
            KeyCode::Char('o') if ctrl => {
                self.close();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = Some(current.saturating_sub(1));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = (current + 1).min(max_scroll);
                self.scroll = (next < max_scroll).then_some(next);
            }
            KeyCode::PageUp => {
                self.scroll = Some(current.saturating_sub(page));
            }
            KeyCode::PageDown => {
                let next = (current + page).min(max_scroll);
                self.scroll = (next < max_scroll).then_some(next);
            }
            KeyCode::Home => {
                self.scroll = Some(0);
            }
            KeyCode::End => {
                self.scroll = None;
            }
            _ => {}
        }
    }

    /// Renders the header and visible slice of `transcript` into at most `max_rows`.
    pub fn panel_lines(
        &self,
        transcript: &DetailedTranscript,
        width: u16,
        max_rows: usize,
    ) -> Vec<Line<'static>> {
        if max_rows == 0 {
            return Vec::new();
        }
        let cols = usize::from(width.max(10));
        let body = transcript.render_lines(cols);
        let total = body.len();
        let body_budget = max_rows.saturating_sub(1);
        let max_scroll = total.saturating_sub(body_budget);
        let top = self.scroll.map_or(max_scroll, |s| s.min(max_scroll));
        let end = (top + body_budget).min(total);
        let range = if total == 0 {
            "0/0".to_string()
        } else {
            format!("{}-{end}/{total}", top + 1)
        };
        let header_style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let header = format!(
            "Detailed transcript ({range}) · Up/Down/PgUp/PgDn · Ctrl-O/Esc Close"
        );
        let mut rows = Vec::with_capacity(1 + body_budget);
        rows.push(Line::from(Span::styled(header, header_style)));
        rows.extend(body.into_iter().skip(top).take(body_budget));
        rows
    }
}

struct AltScreenGuard;

impl AltScreenGuard {
    fn enter() -> io::Result<Self> {
        execute!(io::stdout(), EnterAlternateScreen, Hide)?;
        Ok(Self)
    }
}

impl Drop for AltScreenGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), LeaveAlternateScreen, Show);
    }
}

/// Runs the `Ctrl-O` detailed transcript on the alternate screen so opening
/// and closing it never writes duplicate frames or lines to primary scrollback.
/// Returns any agent transcript entries that arrived while the overlay was open.
pub(super) fn run_overlay(
    agent: &mut AgentPane,
    wakeup: &Wakeup,
) -> io::Result<Vec<TranscriptEntry>> {
    let _guard = AltScreenGuard::enter()?;
    let mut term = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    term.clear()?;
    let mut deferred = Vec::new();
    let mut dirty = true;
    while agent.is_transcript_open() {
        if let Some(printed) = agent.pump() {
            deferred.extend(printed);
            dirty = true;
        }
        if dirty {
            term.draw(|frame| {
                let full = frame.area();
                let margin = ratatui::layout::Margin::new(super::screen::transcript_margin(full.width), 0);
                let area = full.inner(margin);
                let perm_lines = agent.permission_overlay_lines(area.width);
                let working_line = agent.working_line(area.width);
                let footer_h = perm_lines.len() + usize::from(working_line.is_some());
                let body_h = usize::from(area.height).saturating_sub(footer_h);
                let mut rows = agent.transcript_overlay_lines(area.width, body_h);
                while rows.len() < body_h {
                    rows.push(Line::from(""));
                }
                rows.extend(perm_lines);
                if let Some(w) = working_line {
                    rows.push(w);
                }
                {
                    let buf = frame.buffer_mut();
                    for (idx, line) in rows.iter().enumerate() {
                        let y = area.y.saturating_add(idx as u16);
                        if y >= area.bottom() {
                            break;
                        }
                        if line.style.add_modifier.contains(Modifier::REVERSED)
                            || line.style.bg.is_some()
                        {
                            for x in area.x..area.right() {
                                buf[(x, y)].set_style(line.style);
                            }
                        }
                    }
                }
                frame.render_widget(Paragraph::new(rows), area);
            })?;
            dirty = false;
        }
        let timeout_ms = agent.next_clock_tick_ms().unwrap_or(-1);
        let ready = wakeup.wait(timeout_ms)?;
        if ready.timed_out || ready.wakeup || ready.interrupted {
            dirty = true;
        }
        if ready.stdin || ready.interrupted {
            while agent.is_transcript_open() && event::poll(Duration::ZERO)? {
                dirty = true;
                match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        if key.modifiers.contains(KeyModifiers::ALT)
                            && matches!(key.code, KeyCode::Char('0'..='9'))
                            && !agent.permission_overlay_lines(80).is_empty()
                        {
                            if let KeyCode::Char(c) = key.code {
                                let idx = c as usize - '0' as usize;
                                deferred.extend(agent.permission_key(super::permission::PermKey::Number(idx)));
                            }
                        } else {
                            let sz = term.size()?;
                            agent.transcript_key(key, sz.width, usize::from(sz.height));
                        }
                    }
                    Event::Mouse(mouse) => {
                        let code = match mouse.kind {
                            event::MouseEventKind::ScrollUp => KeyCode::Up,
                            event::MouseEventKind::ScrollDown => KeyCode::Down,
                            _ => continue,
                        };
                        let size = term.size()?;
                        agent.transcript_key(KeyEvent::new(code, KeyModifiers::NONE),
                            size.width, usize::from(size.height));
                    }
                    Event::Resize(_, _) => {
                        term.clear()?;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(deferred)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detailed_transcript_keeps_all_items_in_order_and_scrolls() {
        let mut dt = DetailedTranscript::default();
        dt.push_user_prompt("check the build");
        dt.append_thought_chunk("First reasoning block ");
        dt.append_thought_chunk("with full detail.");
        let mut t1 = ToolCall::from_update(&json!({
            "toolCallId": "t1", "title": "README.md", "kind": "read", "status": "in_progress",
            "rawInput": {"path": "README.md"}
        }));
        dt.upsert_tool(&t1);
        t1.apply(&json!({
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "line 1\nline 2\nline 3"}}]
        }));
        dt.upsert_tool(&t1);
        let t2 = ToolCall::from_update(&json!({
            "toolCallId": "t2", "title": "make test", "kind": "execute", "status": "completed",
            "rawInput": {"command": "make test"},
            "content": [{"type": "content", "content": {"type": "text", "text": "all ok"}}]
        }));
        dt.upsert_tool(&t2);
        dt.append_agent_chunk("All checks passed.");

        let all: Vec<String> = dt.render_lines(80).iter().map(ToString::to_string).collect();
        let joined = all.join("\n");
        assert!(joined.contains("> check the build"));
        assert!(joined.contains("First reasoning block with full detail."));
        assert!(joined.contains("README.md") && joined.contains("line 3"));
        assert!(joined.contains("make test") && joined.contains("all ok"));
        assert!(joined.contains("All checks passed."));

        let mut view = TranscriptView::default();
        view.open();
        let total = all.len();
        let tail: Vec<String> = view.panel_lines(&dt, 80, 6).iter().map(ToString::to_string).collect();
        assert!(tail[0].contains("Detailed transcript"));
        assert!(tail.iter().any(|l| l.contains("All checks passed.")));

        view.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), total, 5);
        let head: Vec<String> = view.panel_lines(&dt, 80, 6).iter().map(ToString::to_string).collect();
        assert!(head.iter().any(|l| l.contains("> check the build")), "{head:?}");

        view.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), total, 5);
        assert!(!view.is_open());
    }
}
