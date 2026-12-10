//! The agent's tool calls (ACP `tool_call` and `tool_call_update`).
//!
//! Each tool call stays in `running` (shown in the live area above the input,
//! updating in place) until it completes or fails, then commits ONCE to the
//! transcript with its final status mark and folded output. Active calls also
//! feed the live working status line and permission request metadata.

use std::collections::HashMap;

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::diff::diff_text;

/// A tool call's ACP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
}

impl ToolStatus {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    /// True for completed and failed.
    pub fn ended(self) -> bool {
        matches!(self, Self::Completed | Self::Failed)
    }
}

/// The transcript line of a tool call: status mark, verb, title, location.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolLine {
    pub status: ToolStatus,
    /// The tool kind as a verb ("Read", "Run"); empty when the title
    /// already starts with it.
    pub verb: String,
    pub title: String,
    /// The first location, `path` or `path:line`.
    pub location: Option<String>,
}

/// One tool call as the latest updates describe it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub status: ToolStatus,
    pub locations: Vec<String>,
    pub content: Vec<Value>,
    pub raw_input: Value,
}

/// The verb for an ACP tool kind.
pub fn kind_verb(kind: &str) -> &'static str {
    match kind {
        "read" => "Read",
        "edit" => "Edit",
        "delete" => "Delete",
        "move" => "Move",
        "search" => "Search",
        "execute" => "Run",
        "think" => "Think",
        "fetch" => "Fetch",
        _ => "Tool",
    }
}

impl ToolCall {
    fn new(id: &str) -> Self {
        Self {
            id: id.to_string(),
            kind: "other".to_string(),
            title: "tool call".to_string(),
            status: ToolStatus::Pending,
            locations: Vec::new(),
            content: Vec::new(),
            raw_input: Value::Null,
        }
    }

    /// A tool call built from a `tool_call` or a permission request's
    /// `toolCall`.
    pub fn from_update(update: &Value) -> Self {
        let mut call = Self::new(update["toolCallId"].as_str().unwrap_or_default());
        call.apply(update);
        call
    }

    /// Copies every field that `update` carries.
    pub fn apply(&mut self, update: &Value) {
        if let Some(title) = update["title"].as_str() {
            self.title = title.to_string();
        }
        if let Some(kind) = update["kind"].as_str() {
            self.kind = kind.to_string();
        }
        if let Some(status) = update["status"].as_str().and_then(ToolStatus::parse) {
            self.status = status;
        }
        if let Some(list) = update["locations"].as_array() {
            self.locations = list.iter().filter_map(location_text).collect();
        }
        if let Some(list) = update["content"].as_array() {
            self.content = list.clone();
        }
        if !update["rawInput"].is_null() {
            self.raw_input = update["rawInput"].clone();
        }
    }

    pub fn line(&self) -> ToolLine {
        let verb = kind_verb(&self.kind);
        let repeats = self.title.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(verb));
        ToolLine {
            status: self.status,
            verb: if repeats { String::new() } else { verb.to_string() },
            title: self.title.clone(),
            location: self.locations.first().cloned(),
        }
    }

    /// What the tool acts on: the command for an execute tool, else the
    /// first location.
    pub fn subject(&self) -> Option<String> {
        let command = match &self.raw_input["command"] {
            Value::String(s) => Some(s.clone()),
            Value::Array(parts) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
            _ => None,
        };
        command.filter(|c| !c.is_empty()).or_else(|| self.locations.first().cloned())
    }

    /// Short present-tense label for the live working status line above the input
    /// (e.g. `Reading src/foo.c`, `Running: make test`, `Editing x.rs`).
    pub fn working_label(&self) -> String {
        let strip_prefix_ci = |s: &str, prefixes: &[&str]| -> String {
            let trimmed = s.trim();
            for p in prefixes {
                if trimmed.len() > p.len() && trimmed[..p.len()].eq_ignore_ascii_case(p) {
                    return trimmed[p.len()..].trim().to_string();
                }
            }
            trimmed.to_string()
        };
        match self.kind.as_str() {
            "read" => format!("Reading {}", strip_prefix_ci(&self.title, &["reading ", "read "])),
            "edit" => format!("Editing {}", strip_prefix_ci(&self.title, &["editing ", "edit "])),
            "delete" => format!("Deleting {}", strip_prefix_ci(&self.title, &["deleting ", "delete "])),
            "move" => format!("Moving {}", strip_prefix_ci(&self.title, &["moving ", "move "])),
            "search" => format!("Searching {}", strip_prefix_ci(&self.title, &["searching ", "search "])),
            "fetch" => format!("Fetching {}", strip_prefix_ci(&self.title, &["fetching ", "fetch "])),
            "think" => "Thinking".to_string(),
            "execute" => {
                let target = self
                    .subject()
                    .unwrap_or_else(|| strip_prefix_ci(&self.title, &["running: ", "running ", "run "]));
                format!("Running: {target}")
            }
            _ => {
                let t = self.title.trim();
                if t.is_empty() || t == "tool call" {
                    "Working".to_string()
                } else {
                    t.to_string()
                }
            }
        }
    }

    /// The whole output, as Ctrl-O shows it.
    pub fn output_text(&self) -> String {
        self.content.iter().map(content_body).collect::<Vec<_>>().join("\n")
    }

    /// The output folded: full single line when 1 line, or first line plus a
    /// visible hidden-line count and Ctrl-O expand hint when multiple lines.
    pub fn fold_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let text: Vec<&str> = self
            .content
            .iter()
            .filter(|c| c["type"] == "content")
            .filter_map(|c| c["content"]["text"].as_str())
            .flat_map(str::lines)
            .collect();
        if let Some(first) = text.iter().find(|l| !l.trim().is_empty()) {
            let first = first.trim();
            match text.len() {
                1 => out.push(format!("  ⎿ {first}")),
                n => {
                    let more = n - 1;
                    let noun = if more == 1 { "line" } else { "lines" };
                    out.push(format!("  ⎿ {n} lines · {first}"));
                    out.push(format!("  … ({more} more {noun}; press Ctrl-O to expand)"));
                }
            }
        }
        for c in &self.content {
            match c["type"].as_str() {
                Some("diff") | Some("terminal") => out.push(format!("  ⎿ {}", content_body(c))),
                Some("content") if c["content"]["text"].is_null() => out.push(format!("  ⎿ {}", content_body(c))),
                _ => {}
            }
        }
        out
    }

    /// The tool line and its folded output, as transcript entries.
    fn entries(&self) -> Vec<TranscriptEntry> {
        let mut out = vec![TranscriptEntry::Tool(self.line())];
        out.extend(self.fold_lines().into_iter().map(TranscriptEntry::Dim));
        out
    }
}

/// `path` or `path:line` from an ACP location.
fn location_text(loc: &Value) -> Option<String> {
    let path = loc["path"].as_str()?;
    Some(match loc["line"].as_u64() {
        Some(line) => format!("{path}:{line}"),
        None => path.to_string(),
    })
}

/// One content item as text: its text, a diff's summary, or a terminal's ID.
fn content_body(c: &Value) -> String {
    match c["type"].as_str() {
        Some("diff") => diff_summary(c),
        Some("terminal") => format!("terminal {}", c["terminalId"].as_str().unwrap_or("?")),
        _ => match c["content"]["text"].as_str() {
            Some(text) => text.to_string(),
            None => format!("[{}]", c["content"]["type"].as_str().unwrap_or("content")),
        },
    }
}

/// "+N −M path": the lines added and removed by the diff.
pub fn diff_summary(c: &Value) -> String {
    let d = diff_text(c["oldText"].as_str(), c["newText"].as_str().unwrap_or_default());
    format!("+{} −{} {}", d.added, d.removed, c["path"].as_str().unwrap_or_default())
}

/// The session's tool calls: those still running, in order of their start,
/// and the last printed state for each ID.
#[derive(Debug, Default)]
pub struct Tools {
    running: Vec<ToolCall>,
    printed: HashMap<String, ToolCall>,
    /// The latest tool call that had output: its title and its output.
    last_output: Option<(String, String)>,
}

impl Tools {
    /// A `tool_call`: keeps non-ended calls in `running` (live area above the
    /// input, updating in place) and commits to the transcript once on finish.
    pub fn call(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let call = ToolCall::from_update(update);
        self.running.retain(|c| c.id != call.id);
        self.printed.remove(&call.id);
        self.note_output(&call);
        if call.status.ended() {
            return self.print(call);
        }
        self.running.push(call);
        Vec::new()
    }

    /// A `tool_call_update`: changes the tool call; prints it when it ends.
    pub fn update(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let id = update["toolCallId"].as_str().unwrap_or_default();
        if let Some(pos) = self.running.iter().position(|c| c.id == id) {
            self.running[pos].apply(update);
            let call = self.running[pos].clone();
            self.note_output(&call);
            if call.status.ended() {
                self.running.remove(pos);
                return self.print(call);
            }
            return Vec::new();
        }
        let mut call = self.printed.get(id).cloned().unwrap_or_else(|| ToolCall::new(id));
        let before = (self.printed.contains_key(id), call.status);
        call.apply(update);
        self.note_output(&call);
        if before == (true, call.status) {
            self.printed.insert(id.to_string(), call);
            return Vec::new();
        }
        if call.status.ended() || before.0 {
            return self.print(call);
        }
        self.running.push(call);
        Vec::new()
    }

    /// Prints any still-running tool calls at turn end (e.g. cancelled turn).
    pub fn flush(&mut self) -> Vec<TranscriptEntry> {
        let calls = std::mem::take(&mut self.running);
        calls.into_iter().flat_map(|c| self.print(c)).collect()
    }

    /// The tool calls not printed yet.
    pub fn running(&self) -> &[ToolCall] {
        &self.running
    }

    /// The known state of tool call `id`, if any.
    pub fn get(&self, id: &str) -> Option<&ToolCall> {
        self.running.iter().find(|c| c.id == id).or_else(|| self.printed.get(id))
    }

    /// The latest tool output: the tool's title and the whole text.
    pub fn last_output(&self) -> Option<&(String, String)> {
        self.last_output.as_ref()
    }

    /// Makes `call`'s output the latest when it has any.
    fn note_output(&mut self, call: &ToolCall) {
        if !call.content.is_empty() {
            self.last_output = Some((call.title.clone(), call.output_text()));
        }
    }

    fn print(&mut self, call: ToolCall) -> Vec<TranscriptEntry> {
        let out = call.entries();
        self.printed.insert(call.id.clone(), call);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text_content(t: &str) -> Value {
        json!([{"type": "content", "content": {"type": "text", "text": t}}])
    }

    #[test]
    fn a_running_tool_call_updates_in_place_and_prints_once_on_finish() {
        let mut t = Tools::default();
        let start = t.call(&json!({"toolCallId": "t1", "title": "README.md", "kind": "read", "status": "pending",
            "locations": [{"path": "README.md", "line": 3}]}));
        assert!(start.is_empty());
        assert_eq!(t.running().len(), 1);
        assert_eq!(t.running()[0].status, ToolStatus::Pending);
        assert!(t.update(&json!({"toolCallId": "t1", "status": "in_progress"})).is_empty());
        assert_eq!(t.running()[0].status, ToolStatus::InProgress);
        assert_eq!(t.running()[0].working_label(), "Reading README.md");
        let out = t.update(&json!({"toolCallId": "t1", "status": "completed", "content": text_content("one\ntwo\nthree")}));
        assert!(t.running().is_empty());
        assert_eq!(out[0], TranscriptEntry::Tool(ToolLine {
            status: ToolStatus::Completed,
            verb: "Read".into(),
            title: "README.md".into(),
            location: Some("README.md:3".into()),
        }));
        assert_eq!(out[1], TranscriptEntry::Dim("  ⎿ 3 lines · one".into()));
        assert_eq!(out[2], TranscriptEntry::Dim("  … (2 more lines; press Ctrl-O to expand)".into()));
        assert_eq!(t.last_output(), Some(&("README.md".to_string(), "one\ntwo\nthree".to_string())));
    }

    #[test]
    fn a_title_that_starts_with_the_verb_is_not_repeated() {
        let call = ToolCall::from_update(&json!({"toolCallId": "x", "title": "Run tests", "kind": "execute"}));
        assert_eq!(call.line().verb, "");
        let call = ToolCall::from_update(&json!({"toolCallId": "x", "title": "cargo test", "kind": "execute",
            "rawInput": {"command": "cargo test"}}));
        assert_eq!(call.line().verb, "Run");
        assert_eq!(call.subject().as_deref(), Some("cargo test"));
    }

    #[test]
    fn diff_and_terminal_content_fold_to_summaries() {
        let call = ToolCall::from_update(&json!({"toolCallId": "e", "title": "a.rs", "kind": "edit", "status": "completed",
            "content": [
                {"type": "diff", "path": "a.rs", "oldText": "a\nb\nc\n", "newText": "a\nB\nB2\nc\n"},
                {"type": "terminal", "terminalId": "term-1"}
            ]}));
        assert_eq!(call.fold_lines(), ["  ⎿ +2 −1 a.rs", "  ⎿ terminal term-1"]);
    }

    #[test]
    fn turn_end_flushes_running_calls_and_a_later_end_prints_again() {
        let mut t = Tools::default();
        assert!(t.call(&json!({"toolCallId": "t1", "title": "x", "status": "in_progress"})).is_empty());
        let flushed = t.flush();
        assert!(matches!(&flushed[0], TranscriptEntry::Tool(l) if l.status == ToolStatus::InProgress));
        assert!(t.running().is_empty());
        assert!(t.update(&json!({"toolCallId": "t1", "title": "y"})).is_empty());
        let out = t.update(&json!({"toolCallId": "t1", "status": "failed"}));
        assert!(matches!(&out[0], TranscriptEntry::Tool(l) if l.status == ToolStatus::Failed && l.title == "y"));
    }
}
