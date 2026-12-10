//! The agent's tool calls (ACP `tool_call` and `tool_call_update`).
//!
//! Each tool call stays in `running` (shown in the live area above the input,
//! updating in place) until it completes or fails, then commits ONCE to the
//! transcript with its final status mark and folded output. Active calls also
//! feed the live working status line and permission request metadata.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::diff::diff_text;
use super::format_ui::{format_display_path, format_title_paths};
use super::tool_render::{finished_tool_entries, grouped_tool_entry, has_diff_content};

/// A tool call's ACP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

impl ToolStatus {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// True for completed, failed, and cancelled.
    pub fn ended(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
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
        self.line_for(None, None)
    }

    /// R2: Formats the tool line with cwd/`~`-relative paths and omits
    /// `location` when `title` already contains it.
    pub fn line_for(&self, cwd: Option<&Path>, home: Option<&Path>) -> ToolLine {
        let verb = kind_verb(&self.kind);
        let title = match cwd {
            Some(base) => format_title_paths(&self.title, base, home),
            None => self.title.clone(),
        };
        let repeats = title
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case(verb));
        let location = self
            .locations
            .first()
            .map(|loc| match cwd {
                Some(base) => format_display_path(loc, base, home),
                None => loc.clone(),
            })
            .filter(|loc| !title.contains(loc.as_str()));
        ToolLine {
            status: self.status,
            verb: if repeats { String::new() } else { verb.to_string() },
            title,
            location,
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

    /// The tool line and its inline diff or collapsed output, as transcript entries.
    pub fn entries(&self, cwd: Option<&Path>, home: Option<&Path>) -> Vec<TranscriptEntry> {
        finished_tool_entries(self, cwd, home)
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

/// The session's tool calls: those still running (live in-place above input),
/// any pending completed group of the same kind, and the last printed state.
#[derive(Debug, Default)]
pub struct Tools {
    running: Vec<ToolCall>,
    printed: HashMap<String, ToolCall>,
    pending_group: Vec<ToolCall>,
    last_output: Option<(String, String)>,
    cwd: Option<PathBuf>,
    home: Option<PathBuf>,
}

impl Tools {
    pub fn set_paths(&mut self, cwd: PathBuf, home: Option<PathBuf>) {
        self.cwd = Some(cwd);
        self.home = home;
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.cwd.as_deref()
    }

    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// A `tool_call`: keeps non-ended calls in `running` (live area above the
    /// input, updating in place) and commits to the transcript once on finish.
    pub fn call(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let call = ToolCall::from_update(update);
        self.running.retain(|c| c.id != call.id);
        self.printed.remove(&call.id);
        self.note_output(&call);
        if call.status.ended() {
            return self.finish_call(call);
        }
        let out = self.flush_group();
        self.running.push(call);
        out
    }

    /// A `tool_call_update`: changes the tool call; groups/prints it when it ends.
    pub fn update(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let id = update["toolCallId"].as_str().unwrap_or_default();
        if let Some(pos) = self.running.iter().position(|c| c.id == id) {
            self.running[pos].apply(update);
            let call = self.running[pos].clone();
            self.note_output(&call);
            if call.status.ended() {
                self.running.remove(pos);
                return self.finish_call(call);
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
            return self.finish_call(call);
        }
        self.running.push(call);
        Vec::new()
    }

    /// Flushes any pending consecutive completed tool-call group.
    pub fn flush_group(&mut self) -> Vec<TranscriptEntry> {
        let group = std::mem::take(&mut self.pending_group);
        match group.len() {
            0 => Vec::new(),
            1 => self.print(group.into_iter().next().unwrap()),
            n => {
                let kind = group[0].kind.clone();
                for c in group {
                    self.printed.insert(c.id.clone(), c);
                }
                vec![grouped_tool_entry(&kind, n)]
            }
        }
    }

    /// Marks every currently running tool call as cancelled and commits it
    /// once (used immediately when Esc interrupts a running turn).
    pub fn cancel_running(&mut self) -> Vec<TranscriptEntry> {
        let mut out = self.flush_group();
        let calls = std::mem::take(&mut self.running);
        for mut c in calls {
            c.status = ToolStatus::Cancelled;
            out.push(TranscriptEntry::Tool(c.line_for(self.cwd(), self.home())));
            self.printed.insert(c.id.clone(), c);
        }
        out
    }

    /// Prints any still-running tool calls and pending group at turn end.
    pub fn flush(&mut self) -> Vec<TranscriptEntry> {
        let mut out = self.flush_group();
        let calls = std::mem::take(&mut self.running);
        for c in calls {
            out.extend(self.print(c));
        }
        out
    }

    /// The tool calls not printed yet.
    pub fn running(&self) -> &[ToolCall] {
        &self.running
    }

    /// The known state of tool call `id`, if any.
    pub fn get(&self, id: &str) -> Option<&ToolCall> {
        self.running
            .iter()
            .find(|c| c.id == id)
            .or_else(|| self.pending_group.iter().find(|c| c.id == id))
            .or_else(|| self.printed.get(id))
    }

    /// The latest tool output: the tool's title and the whole text.
    pub fn last_output(&self) -> Option<&(String, String)> {
        self.last_output.as_ref()
    }

    fn note_output(&mut self, call: &ToolCall) {
        if !call.content.is_empty() {
            self.last_output = Some((call.title.clone(), call.output_text()));
        }
    }

    fn finish_call(&mut self, call: ToolCall) -> Vec<TranscriptEntry> {
        if call.status != ToolStatus::Completed || has_diff_content(&call) {
            let mut out = self.flush_group();
            out.extend(self.print(call));
            return out;
        }
        let same_kind = self
            .pending_group
            .first()
            .is_none_or(|first| first.kind == call.kind);
        let out = if same_kind {
            Vec::new()
        } else {
            self.flush_group()
        };
        self.pending_group.push(call);
        out
    }

    fn print(&mut self, call: ToolCall) -> Vec<TranscriptEntry> {
        let out = call.entries(self.cwd(), self.home());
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
        let out = t.update(&json!({"toolCallId": "t1", "status": "completed", "content": text_content("one\ntwo\nthree\nfour\nfive")}));
        assert!(out.is_empty());
        let flushed = t.flush_group();
        assert!(t.running().is_empty());
        assert_eq!(flushed[0], TranscriptEntry::Tool(ToolLine {
            status: ToolStatus::Completed,
            verb: "Read".into(),
            title: "README.md".into(),
            location: Some("README.md:3".into()),
        }));
        assert_eq!(flushed[1], TranscriptEntry::Dim("  one".into()));
        assert_eq!(flushed[3], TranscriptEntry::Dim("  three".into()));
        assert_eq!(flushed[4], TranscriptEntry::Dim("  … +2 lines (Ctrl-O)".into()));
        assert_eq!(t.last_output(), Some(&("README.md".to_string(), "one\ntwo\nthree\nfour\nfive".to_string())));
    }

    #[test]
    fn consecutive_completed_reads_group_and_duplicate_locations_are_omitted() {
        let mut t = Tools::default();
        t.set_paths(PathBuf::from("/home/rich/proj"), Some(PathBuf::from("/home/rich")));
        let call = ToolCall::from_update(&json!({
            "toolCallId": "d1", "title": "Read /home/rich/proj/src/a.rs", "kind": "read", "status": "completed",
            "locations": [{"path": "/home/rich/proj/src/a.rs"}]
        }));
        let line = call.line_for(t.cwd(), t.home());
        assert_eq!(line.title, "Read src/a.rs");
        assert_eq!(line.location, None);
        for i in 1..=30 {
            assert!(t.call(&json!({"toolCallId": format!("r{i}"), "title": format!("Read f{i}.c"), "kind": "read", "status": "completed"})).is_empty());
        }
        let flushed = t.flush_group();
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0], TranscriptEntry::Tool(ToolLine {
            status: ToolStatus::Completed, verb: String::new(), title: "Read 30 files".into(), location: None,
        }));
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
    fn diff_and_terminal_content_render_inline() {
        let call = ToolCall::from_update(&json!({"toolCallId": "e", "title": "a.rs", "kind": "edit", "status": "completed",
            "content": [
                {"type": "diff", "path": "a.rs", "oldText": "a\nb\nc\n", "newText": "a\nB\nB2\nc\n"},
                {"type": "terminal", "terminalId": "term-1"}
            ]}));
        let entries = call.entries(None, None);
        assert_eq!(entries[1], TranscriptEntry::Dim("  ⎿ +2 −1 a.rs".into()));
        assert_eq!(entries.last(), Some(&TranscriptEntry::Dim("  ⎿ terminal term-1".into())));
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
