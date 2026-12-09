//! Turns the session updates that carry text (messages, reasoning, tool
//! calls, the plan) into transcript lines.
//!
//! The transcript is the terminal's own scrollback, so a printed line cannot
//! change. The agent's text is printed one whole line at a time; the line
//! still arriving is shown in the live area above the input (`live`). The
//! agent's reasoning is printed as one folded line when it ends; Ctrl-O shows
//! the whole text of the latest reasoning in a panel (`last_thought`).

use std::collections::HashMap;

use serde_json::Value;

use super::commands::TranscriptEntry;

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
    /// The agent's line that has no newline yet.
    Agent(String),
    /// The folded form of the reasoning still arriving.
    Thought(String),
}

/// Builds transcript entries from text-bearing session updates.
#[derive(Debug, Default)]
pub struct Stream {
    block: Block,
    /// The open user or agent block's text not printed yet.
    tail: String,
    /// The open reasoning block's text.
    thought: String,
    last_thought: String,
    /// Tool call ID to its title and status.
    tools: HashMap<String, (String, String)>,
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

impl Stream {
    /// Text of the person's message (from replay or another client).
    pub fn user_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::User);
        self.tail.push_str(text);
        out
    }

    /// Text of the agent's message: whole lines are printed at once.
    pub fn agent_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let mut out = self.switch(Block::Agent);
        self.tail.push_str(text);
        while let Some(nl) = self.tail.find('\n') {
            let line: String = self.tail.drain(..=nl).collect();
            out.push(TranscriptEntry::Agent(line.trim_end_matches(['\n', '\r']).to_string()));
        }
        out
    }

    /// Text of the agent's reasoning: printed folded when the block ends.
    pub fn thought_chunk(&mut self, text: &str) -> Vec<TranscriptEntry> {
        let out = self.switch(Block::Thought);
        self.thought.push_str(text);
        out
    }

    /// Ends the open block and returns what it still has to print.
    pub fn close(&mut self) -> Vec<TranscriptEntry> {
        self.switch(Block::None)
    }

    /// A new tool call: one line with its status and title.
    pub fn tool_call(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let mut out = self.close();
        let id = str_field(update, "toolCallId").unwrap_or_default();
        let title = str_field(update, "title").unwrap_or_else(|| "tool call".to_string());
        let status = str_field(update, "status").unwrap_or_else(|| "pending".to_string());
        out.push(tool_line(&status, &title));
        self.tools.insert(id, (title, status));
        out
    }

    /// A tool call's update: a new line when its status changes.
    pub fn tool_update(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let id = str_field(update, "toolCallId").unwrap_or_default();
        let entry = self
            .tools
            .entry(id)
            .or_insert_with(|| ("tool call".to_string(), String::new()));
        if let Some(title) = str_field(update, "title") {
            entry.0 = title;
        }
        let Some(status) = str_field(update, "status").filter(|s| *s != entry.1) else {
            return Vec::new();
        };
        entry.1 = status;
        let line = tool_line(&entry.1, &entry.0);
        let mut out = self.close();
        out.push(line);
        out
    }

    /// The agent's plan: one line with its progress and the entry in progress.
    pub fn plan(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let mut out = self.close();
        let entries = update.get("entries").and_then(Value::as_array).cloned().unwrap_or_default();
        let done = entries.iter().filter(|e| status_of(e) == "completed").count();
        let mut line = format!("Plan: {done} of {} done", entries.len());
        if let Some(current) = entries.iter().find(|e| status_of(e) == "in_progress") {
            line.push_str(&format!("; in progress: {}", str_field(current, "content").unwrap_or_default()));
        }
        out.push(TranscriptEntry::Plain(line));
        out
    }

    /// The text still arriving, if any.
    pub fn live(&self) -> Option<Live> {
        match self.block {
            Block::Agent if !self.tail.is_empty() => Some(Live::Agent(self.tail.clone())),
            Block::Thought => Some(Live::Thought(fold_thought(&self.thought))),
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

    fn switch(&mut self, next: Block) -> Vec<TranscriptEntry> {
        if self.block == next {
            return Vec::new();
        }
        let mut out = Vec::new();
        match self.block {
            Block::User => {
                let text = std::mem::take(&mut self.tail);
                out.push(TranscriptEntry::UserMessage(text.trim_end().to_string()));
            }
            Block::Agent if !self.tail.is_empty() => {
                out.push(TranscriptEntry::Agent(std::mem::take(&mut self.tail)));
            }
            Block::Thought => {
                self.last_thought = std::mem::take(&mut self.thought);
                out.push(TranscriptEntry::Dim(fold_thought(&self.last_thought)));
            }
            _ => {}
        }
        self.block = next;
        out
    }
}

fn tool_line(status: &str, title: &str) -> TranscriptEntry {
    TranscriptEntry::Plain(format!("[{status}] {title}"))
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn status_of(entry: &Value) -> &str {
    entry.get("status").and_then(Value::as_str).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn agent_text_prints_whole_lines_and_keeps_the_tail_live() {
        let mut s = Stream::default();
        assert!(s.agent_chunk("Hello ").is_empty());
        assert_eq!(s.live(), Some(Live::Agent("Hello ".into())));
        let out = s.agent_chunk("world\nsecond");
        assert_eq!(out, vec![TranscriptEntry::Agent("Hello world".into())]);
        assert_eq!(s.close(), vec![TranscriptEntry::Agent("second".into())]);
        assert_eq!(s.live(), None);
    }

    #[test]
    fn reasoning_folds_to_one_line_and_stays_open_for_ctrl_o() {
        let mut s = Stream::default();
        s.thought_chunk("Let me look at the ");
        s.thought_chunk("files first.");
        assert_eq!(s.live(), Some(Live::Thought("Thinking… Let me look at the files first.".into())));
        let out = s.agent_chunk("Done.\n");
        assert_eq!(out[0], TranscriptEntry::Dim("Thinking… Let me look at the files first.".into()));
        assert_eq!(out[1], TranscriptEntry::Agent("Done.".into()));
        assert_eq!(s.last_thought(), "Let me look at the files first.");
        let long = "word ".repeat(40);
        let folded = fold_thought(&long);
        assert!(folded.ends_with('…') && folded.chars().count() <= FOLD_CHARS + 12);
    }

    #[test]
    fn user_text_prints_as_one_message_when_it_ends() {
        let mut s = Stream::default();
        assert!(s.user_chunk("fix the ").is_empty());
        s.user_chunk("tests");
        let out = s.agent_chunk("ok\n");
        assert_eq!(out[0], TranscriptEntry::UserMessage("fix the tests".into()));
    }

    #[test]
    fn tool_calls_and_plan_print_one_line_each() {
        let mut s = Stream::default();
        let out = s.tool_call(&json!({"toolCallId": "t1", "title": "Read a.txt", "status": "pending"}));
        assert_eq!(out, vec![TranscriptEntry::Plain("[pending] Read a.txt".into())]);
        assert!(s.tool_update(&json!({"toolCallId": "t1", "status": "pending"})).is_empty());
        let out = s.tool_update(&json!({"toolCallId": "t1", "status": "completed"}));
        assert_eq!(out, vec![TranscriptEntry::Plain("[completed] Read a.txt".into())]);
        let out = s.plan(&json!({"entries": [
            {"content": "a", "status": "completed"},
            {"content": "b", "status": "in_progress"},
            {"content": "c", "status": "pending"}
        ]}));
        assert_eq!(out, vec![TranscriptEntry::Plain("Plan: 1 of 3 done; in progress: b".into())]);
    }

    #[test]
    fn content_text_reads_text_blocks_and_marks_others() {
        assert_eq!(content_text(&json!({"content": {"type": "text", "text": "hi"}})), "hi");
        assert_eq!(content_text(&json!({"content": {"type": "image", "data": ""}})), "[image]");
        assert_eq!(content_text(&json!({"text": "legacy"})), "legacy");
    }
}
