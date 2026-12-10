//! Turns text-bearing ACP session updates (messages and reasoning) into
//! transcript entries. Tool calls and the plan are in `turn.rs`.
//!
//! Agent lines pass through `MarkdownStream` as complete lines arrive; the
//! partial line still arriving renders in the live area (`live`). Trailing
//! blank lines at the end of an agent message are dropped so exactly one blank
//! line separates blocks. Incoming `backmux msg` headers render as a dim
//! `"Message from <sender>"` line followed by the message body (R1).

use ratatui::text::Line;
use serde_json::Value;

use super::commands::TranscriptEntry;
use super::format_ui::parse_backmux_msg;
use super::markdown::MarkdownStream;

/// Longest folded reasoning line, in characters after "Thinking… ".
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
    tail: String,
    thought: String,
    last_thought: String,
    md: MarkdownStream,
    pending_blank: bool,
    need_gap_before_agent: bool,
    last_printed_nonblank: bool,
}

/// The text of a content block: its `text`, or a mark for other content.
pub fn content_text(update: &Value) -> String {
    let content = update.get("content").unwrap_or(update);
    if let Some(text) = content.get("text").and_then(Value::as_str) {
        return text.to_string();
    }
    match content.get("type").and_then(Value::as_str) {
        Some(kind) => format!("[{kind}]"),
        None => String::new(),
    }
}

/// The one-line form of reasoning text: "Thinking… " and its first words.
pub fn fold_thought(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.chars().count() <= FOLD_CHARS {
        return format!("Thinking… {words}").trim_end().to_string();
    }
    let mut cut: String = words.chars().take(FOLD_CHARS).collect();
    if let Some(space) = cut.rfind(' ') {
        cut.truncate(space);
    }
    format!("Thinking… {cut}…")
}

/// Formats a live `msg_queued` broker event as a concise transcript notice.
pub fn msg_queued_notice(event: &Value) -> Vec<TranscriptEntry> {
    let from = event["from"].as_str().filter(|s| !s.is_empty());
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
    pub fn note_tool_printed(&mut self) {
        self.need_gap_before_agent = true;
        self.last_printed_nonblank = true;
    }

    pub fn note_blank_emitted(&mut self) {
        self.need_gap_before_agent = false;
        self.last_printed_nonblank = false;
    }

    pub fn needs_trailing_blank(&self) -> bool {
        self.last_printed_nonblank
    }

    pub fn user_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::User);
        self.tail.push_str(text);
        out
    }

    pub fn agent_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let mut out = self.switch(Block::Agent);
        self.tail.push_str(text);
        while let Some(nl) = self.tail.find('\n') {
            let raw: String = self.tail.drain(..=nl).collect();
            let line = raw.trim_end_matches(['\n', '\r']);
            self.push_md_line(line, &mut out);
        }
        out
    }

    pub fn thought_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::Thought);
        self.thought.push_str(text);
        out
    }

    pub fn close(&mut self) -> Vec<TranscriptEntry> {
        self.switch(Block::None)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn live(&self) -> Option<Live> {
        match self.block {
            Block::Agent if !self.tail.is_empty() => Some(Live::Agent(self.md.render_live(&self.tail))),
            Block::Thought => Some(Live::Thought(fold_thought(&self.thought))),
            _ => None,
        }
    }

    pub fn last_thought(&self) -> &str {
        if self.block == Block::Thought {
            &self.thought
        } else {
            &self.last_thought
        }
    }

    fn push_md_line(&mut self, line: &str, out: &mut Vec<TranscriptEntry>) {
        let rendered = self.md.push_line(line);
        for styled in rendered {
            let is_empty = styled.spans.iter().all(|s| s.content.trim().is_empty());
            if is_empty {
                if self.last_printed_nonblank {
                    self.pending_blank = true;
                }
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
    }

    fn switch(&mut self, next: Block) -> Vec<TranscriptEntry> {
        if self.block == next {
            return Vec::new();
        }
        let mut out = Vec::new();
        match self.block {
            Block::User => {
                let text = std::mem::take(&mut self.tail);
                let trimmed = text.trim_end();
                if let Some((sender, body)) = parse_backmux_msg(trimmed) {
                    out.push(TranscriptEntry::Dim(format!("Message from {sender}")));
                    for line in body.split('\n') {
                        out.push(TranscriptEntry::Plain(line.to_string()));
                    }
                } else {
                    out.push(TranscriptEntry::UserMessage(trimmed.to_string()));
                }
                out.push(TranscriptEntry::Plain(String::new()));
                self.need_gap_before_agent = false;
                self.last_printed_nonblank = false;
            }
            Block::Agent => {
                if !self.tail.is_empty() {
                    let rem = std::mem::take(&mut self.tail);
                    let line = rem.trim_end_matches(['\n', '\r']);
                    self.push_md_line(line, &mut out);
                }
                for styled in self.md.finish() {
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
                out.push(TranscriptEntry::Dim(fold_thought(&self.last_thought)));
                self.need_gap_before_agent = true;
                self.last_printed_nonblank = true;
            }
            Block::None => {}
        }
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
    fn backmux_msg_user_chunk_renders_sender_and_body_without_header() {
        let mut s = Stream::default();
        s.user_chunk("[msg from curious_blade to trained_kernel; reply with the backmux_msg tool to curious_blade] Reply with exactly: got it");
        let out = s.close();
        assert_eq!(out[0], TranscriptEntry::Dim("Message from curious_blade".into()));
        assert_eq!(out[1], TranscriptEntry::Plain("Reply with exactly: got it".into()));
        assert_eq!(out[2], TranscriptEntry::Plain(String::new()));
    }

    #[test]
    fn content_text_reads_text_blocks_and_marks_others() {
        assert_eq!(content_text(&json!({"content": {"type": "text", "text": "hi"}})), "hi");
        assert_eq!(content_text(&json!({"content": {"type": "image", "data": ""}})), "[image]");
        assert_eq!(content_text(&json!({"text": "legacy"})), "legacy");
    }
}
