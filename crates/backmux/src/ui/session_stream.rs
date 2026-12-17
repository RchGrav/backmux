//! Turns text-bearing ACP session updates (messages and reasoning) into
//! transcript entries. Tool calls and the plan are in `turn.rs`.
//!
//! Agent lines pass through `MarkdownStream` as complete lines arrive; the
//! partial line still arriving renders in the live area (`live`). Trailing
//! blank lines at the end of an agent message are dropped so exactly one blank
//! line separates blocks. Broker-delivered `backmux msg` turns (marked by
//! `_meta.backmux.msg`) render as a dim `"Message from <sender>"` line
//! followed by the message body.

use ratatui::text::Line;
use serde_json::Value;

use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::format_ui::{parse_backmux_msg, sanitize_agent_text, AgentTextSanitizer};
use super::markdown::MarkdownStream;

/// What a session call asks the caller to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Send this JSON-RPC message to the broker.
    Send(Value),
    /// Print these entries in the transcript.
    Print(Vec<TranscriptEntry>),
}

/// Where the session is attached and how this pane joins it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTarget {
    /// The broker's record ID.
    pub broker_id: String,
    /// The harness name: the status line's first item and the prefix of
    /// the harness's commands.
    pub harness: String,
    /// The machine the harness runs on, when it is not this one.
    pub machine: Option<String>,
    /// The folder named in `session/resume` or `session/load`.
    pub cwd: String,
    /// Ask for control when joining (`_meta.backmux.role`).
    pub want_control: bool,
    /// The name other clients' notices use (`_meta.backmux.client.name`).
    pub client_name: String,
    /// Optional policy the interface applies automatically upon holding control.
    pub desired_policy: Option<PolicyChoice>,
}

/// Maximum number of characters in the reasoning excerpt.
const FOLD_CHARS: usize = 60;

/// The kind of text block that is still open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Block {
    #[default]
    None,
    User,
    Agent,
    Thought,
}

/// The text still arriving, for the live area above the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Live {
    /// The agent's partial line that has no newline yet, styled.
    Agent(Line<'static>),
    /// The folded form of the reasoning still arriving.
    Thought(String),
}

/// Builds transcript entries from text-bearing session updates.
#[derive(Debug, Default)]
pub struct Stream {
    block: Block,
    message: Option<usize>,
    committed: bool,
    /// Open user or agent block's text not printed yet.
    tail: String,
    /// True when the open `Block::User` came from `_meta.backmux.msg`.
    user_from_msg: bool,
    /// Open reasoning block's accumulated text.
    thought: String,
    last_thought: String,
    md: MarkdownStream,
    /// Blank line held inside an agent block until non-blank content follows.
    pending_blank: bool,
    /// True after thinking or tool lines so the next agent answer starts with 1 blank line.
    need_gap_before_agent: bool,
    /// True when the last emitted entry was a non-blank transcript line.
    last_printed_nonblank: bool,
    /// Stateful sanitizers so escape sequences split across chunks stay stripped.
    agent_san: AgentTextSanitizer,
    thought_san: AgentTextSanitizer,
    user_san: AgentTextSanitizer,
}

/// The text of a content block: its `text`, or a mark for other content.
pub fn content_text(update: &Value) -> String {
    crate::acp::messages::content_text(update.get("content").unwrap_or(update))
}

/// Limit work on each redraw to the visible excerpt. The full text stays
/// available in the detailed transcript.
fn fold_thought(text: &str, live: bool) -> String {
    let label = if live { "Thinking…" } else { "Reasoning" };
    let mut excerpt = String::new();
    let mut space = false;
    let mut len = 0;
    for ch in text.chars() {
        if ch.is_whitespace() {
            space = len > 0;
            continue;
        }
        if len + usize::from(space) >= FOLD_CHARS {
            if !space {
                if let Some(at) = excerpt.rfind(' ') {
                    excerpt.truncate(at);
                }
            }
            excerpt.push('…');
            break;
        }
        if space {
            excerpt.push(' ');
            len += 1;
            space = false;
        }
        excerpt.push(ch);
        len += 1;
    }
    if excerpt.is_empty() { return label.into(); }
    let separator = if live { " " } else { " · " };
    format!("{label}{separator}{excerpt}")
}

/// Formats a live `msg_queued` broker event as a concise transcript notice.
pub fn msg_queued_notice(event: &Value) -> Vec<TranscriptEntry> {
    let from = event["from"]
        .as_str()
        .map(sanitize_agent_text)
        .filter(|s| !s.is_empty());
    let pos = event["position"].as_u64();
    let text = match (from, pos) {
        (Some(f), Some(p)) => format!("Message from {f} queued (position {p})."),
        (None, Some(p)) => format!("Message queued (position {p})."),
        (Some(f), None) => format!("Message from {f} queued."),
        (None, None) => "Message queued.".to_string(),
    };
    vec![TranscriptEntry::Notice(text)]
}

impl Stream {
    /// A replacement discards the live tail and any partial Markdown table.
    /// Lines already in terminal scrollback can only be corrected by appending.
    pub(super) fn select_message(&mut self, index: Option<usize>, replaced: bool) -> Vec<TranscriptEntry> {
        let mut out = Vec::new();
        let changed = self.message != index;
        let committed = self.committed || changed;
        if changed {
            out.extend(self.end_turn());
            self.message = index;
        } else if replaced {
            self.block = Block::None;
            self.tail.clear();
            self.thought.clear();
            self.user_from_msg = false;
            self.pending_blank = false;
            self.md.finish();
        }
        if replaced && committed {
            out.push(TranscriptEntry::Dim("Message updated. Press Ctrl-O for the current transcript.".into()));
        }
        if changed || replaced {
            self.committed = false;
        }
        out
    }

    /// Sanitizes an incoming agent chunk, preserving escape-sequence state across chunks.
    pub fn sanitize_agent(&mut self, s: &str) -> String {
        self.agent_san.push(s)
    }

    /// Sanitizes an incoming reasoning chunk, preserving escape-sequence state across chunks.
    pub fn sanitize_thought(&mut self, s: &str) -> String {
        self.thought_san.push(s)
    }

    /// Sanitizes an incoming user chunk, preserving escape-sequence state across chunks.
    pub fn sanitize_user(&mut self, s: &str) -> String {
        self.user_san.push(s)
    }

    /// Sets the terminal width used when formatting Markdown tables and rules.
    pub fn set_width(&mut self, width: u16) {
        self.md.set_width(width);
    }

    /// Notes that a tool block printed lines, so an agent answer that follows
    /// will be separated from it by 1 blank line.
    pub fn note_tool_printed(&mut self) {
        self.need_gap_before_agent = true;
        self.last_printed_nonblank = true;
    }

    /// Notes that a blank separator line was just emitted externally.
    pub fn note_blank_emitted(&mut self) {
        self.need_gap_before_agent = false;
        self.last_printed_nonblank = false;
    }

    /// True when a trailing blank separator should be emitted at turn end.
    pub fn needs_trailing_blank(&self) -> bool {
        self.last_printed_nonblank
    }

    /// Text of a user message (from replay, another client, or `backmux msg`).
    pub fn user_chunk(&mut self, text: &str, from_msg: bool) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::User);
        if from_msg {
            self.user_from_msg = true;
        }
        self.tail.push_str(text);
        out
    }

    /// Text of the agent's message: whole lines are rendered and printed at once.
    pub fn agent_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let mut out = self.switch(Block::Agent);
        self.tail.push_str(text);
        while let Some(nl) = self.tail.find('\n') {
            let raw: String = self.tail.drain(..=nl).collect();
            let line = raw.trim_end_matches(['\n', '\r']);
            self.push_md_line(line, &mut out);
            self.committed |= !out.is_empty();
        }
        out
    }

    /// Text of the agent's reasoning: printed folded when the block ends.
    pub fn thought_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::Thought);
        self.thought.push_str(text);
        out
    }

    /// Ends the open block (preserving an open code fence across mid-turn tool
    /// calls), resets stream sanitizers so an unterminated escape sequence
    /// cannot eat text after the tool call, and returns any entries to print.
    pub fn close(&mut self) -> Vec<TranscriptEntry> {
        self.agent_san.reset();
        self.thought_san.reset();
        self.user_san.reset();
        self.switch(Block::None)
    }

    /// Ends the open block and resets any unclosed code fence and sanitizers at turn boundary.
    pub fn end_turn(&mut self) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::None);
        self.md.reset_code_fence();
        self.agent_san.reset();
        self.thought_san.reset();
        self.user_san.reset();
        out
    }

    /// Resets all streaming state (used when starting a fresh session on `/clear`).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn activity(&self) -> &'static str {
        match self.block {
            Block::Thought => "Thinking",
            Block::Agent => "Responding",
            _ => "Working",
        }
    }

    /// The text still arriving, if any, for the live area above the input.
    pub fn live(&self) -> Option<Live> {
        match self.block {
            Block::Agent if !self.tail.is_empty() => Some(Live::Agent(self.md.render_live(&self.tail))),
            Block::Thought => Some(Live::Thought(fold_thought(&self.thought, true))),
            _ => None,
        }
    }

    /// The latest reasoning, whole: the open block's, else the last one's.
    pub fn last_thought(&self) -> &str {
        if self.block == Block::Thought {
            &self.thought
        } else {
            &self.last_thought
        }
    }

    fn push_md_line(&mut self, line: &str, out: &mut Vec<TranscriptEntry>) {
        let in_code = self.md.in_code_block();
        let rendered = self.md.push_line(line);
        for styled in rendered {
            let is_empty = styled.spans.iter().all(|s| s.content.trim().is_empty());
            if is_empty && !in_code {
                if self.last_printed_nonblank {
                    self.pending_blank = true;
                }
                continue;
            }
            if self.need_gap_before_agent {
                out.push(TranscriptEntry::Separator);
                self.need_gap_before_agent = false;
                self.pending_blank = false;
            } else if self.pending_blank {
                out.push(TranscriptEntry::Separator);
                self.pending_blank = false;
            }
            out.push(TranscriptEntry::Styled(styled));
            self.last_printed_nonblank = true;
        }
    }

    fn switch(&mut self, next: Block) -> Vec<TranscriptEntry> {
        if self.block == next {
            return Vec::new();
        }
        let mut out = Vec::new();
        match self.block {
            Block::User => {
                let text = std::mem::take(&mut self.tail);
                let from_msg = std::mem::replace(&mut self.user_from_msg, false);
                let trimmed = text.trim_end();
                if let Some((sender, body)) = from_msg.then(|| parse_backmux_msg(trimmed)).flatten() {
                    out.push(TranscriptEntry::Dim(format!("Message from {sender}")));
                    for line in body.split('\n') {
                        out.push(TranscriptEntry::Plain(line.to_string()));
                    }
                } else {
                    out.push(TranscriptEntry::UserMessage(trimmed.to_string()));
                }
                out.push(TranscriptEntry::Separator);
                self.need_gap_before_agent = false;
                self.last_printed_nonblank = false;
            }
            Block::Agent => {
                if !self.tail.is_empty() {
                    let rem = std::mem::take(&mut self.tail);
                    let line = rem.trim_end_matches(['\n', '\r']);
                    self.push_md_line(line, &mut out);
                }
                for styled in self.md.flush_tables() {
                    let is_empty = styled.spans.iter().all(|s| s.content.trim().is_empty());
                    if is_empty {
                        continue;
                    }
                    if self.need_gap_before_agent {
                        out.push(TranscriptEntry::Plain(String::new()));
                        self.need_gap_before_agent = false;
                        self.pending_blank = false;
                    } else if self.pending_blank {
                        out.push(TranscriptEntry::Plain(String::new()));
                        self.pending_blank = false;
                    }
                    out.push(TranscriptEntry::Styled(styled));
                    self.last_printed_nonblank = true;
                }
                self.pending_blank = false;
            }
            Block::Thought => {
                self.last_thought = std::mem::take(&mut self.thought);
                out.push(TranscriptEntry::Dim(fold_thought(&self.last_thought, false)));
                self.need_gap_before_agent = true;
                self.last_printed_nonblank = true;
            }
            Block::None => {}
        }
        self.committed |= !out.is_empty();
        self.block = next;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agent_text_prints_whole_lines_and_keeps_the_tail_live() {
        let mut s = Stream::default();
        assert!(s.agent_chunk("Hello ").is_empty());
        assert_eq!(s.live(), Some(Live::Agent(Line::from("Hello "))));
        let out = s.agent_chunk("world\nsecond");
        assert!(matches!(&out[0], TranscriptEntry::Styled(l) if l.to_string() == "Hello world"));
        let rest = s.close();
        assert!(matches!(&rest[0], TranscriptEntry::Styled(l) if l.to_string() == "second"));
        assert_eq!(s.live(), None);
    }

    #[test]
    fn reasoning_folds_to_one_line_and_stays_open_for_ctrl_o() {
        let mut s = Stream::default();
        s.thought_chunk("Let me look at the ");
        s.thought_chunk("files first.");
        assert_eq!(s.live(), Some(Live::Thought("Thinking… Let me look at the files first.".into())));
        let out = s.agent_chunk("Done.\n");
        assert_eq!(out[0], TranscriptEntry::Dim("Reasoning · Let me look at the files first.".into()));
        assert_eq!(out[1], TranscriptEntry::Separator);
        assert!(matches!(&out[2], TranscriptEntry::Styled(l) if l.to_string() == "Done."));
        assert_eq!(s.last_thought(), "Let me look at the files first.");
        let long = "word ".repeat(40);
        let folded = fold_thought(&long, false);
        assert!(folded.ends_with('…') && folded.chars().count() <= FOLD_CHARS + 13);
    }

    #[test]
    fn user_text_prints_as_one_message_and_only_broker_msg_parses_header() {
        let mut s = Stream::default();
        assert!(s.user_chunk("[msg from root] typed by user", false).is_empty());
        let out = s.agent_chunk("ok\n");
        assert_eq!(out[0], TranscriptEntry::UserMessage("[msg from root] typed by user".into()));

        s.user_chunk("[msg from curious_blade to trained_kernel] Reply with exactly: got it", true);
        let out2 = s.close();
        assert_eq!(out2[0], TranscriptEntry::Dim("Message from curious_blade".into()));
        assert_eq!(out2[1], TranscriptEntry::Plain("Reply with exactly: got it".into()));
    }

    #[test]
    fn code_fence_survives_mid_message_tool_call() {
        let mut s = Stream::default();
        let a = s.agent_chunk("```rust\nline one\n");
        assert!(matches!(&a[0], TranscriptEntry::Styled(l) if l.to_string() == "  line one"));
        assert!(s.close().is_empty());
        let b = s.agent_chunk("line two\n```\nAfter **bold**\n");
        assert!(matches!(&b[0], TranscriptEntry::Styled(l) if l.to_string() == "  line two"));
        assert!(matches!(&b[1], TranscriptEntry::Styled(l) if l.to_string() == "After bold"));
        let _ = s.end_turn();
    }

    #[test]
    fn content_text_reads_text_blocks_and_marks_others() {
        assert_eq!(content_text(&json!({"content": {"type": "text", "text": "hi"}})), "hi");
        assert_eq!(content_text(&json!({"content": {"type": "image", "data": ""}})), "[image]");
        assert_eq!(content_text(&json!({"text": "legacy"})), "legacy");
    }

    #[test]
    fn blank_lines_inside_fenced_code_blocks_are_preserved_across_chunk_splits() {
        for chunks in [
            vec!["```txt\na\n\n\nb\n```\n"],
            vec!["```txt\n", "a\n", "\n", "\n", "b\n", "```\n"],
            vec!["```txt\na\n\n", "\nb\n```\n"],
        ] {
            let mut s = Stream::default();
            let mut last_sep = true;
            let mut rendered = Vec::new();
            for chunk in chunks {
                let entries = s.agent_chunk(chunk);
                for line in super::super::screen::render_entries(&entries, false, &mut last_sep) {
                    rendered.push(line.to_string());
                }
            }
            assert_eq!(rendered, ["  a", "  ", "  ", "  b"]);
        }
    }

    #[test]
    fn sanitizer_resets_at_tool_call_boundary() {
        let mut s = Stream::default();
        let _ = s.sanitize_agent("before \x1b]0;UNTERMINATED");
        let _ = s.close();
        assert_eq!(s.sanitize_agent("after tool\n"), "after tool\n");
    }
}
