//! The agent's tool calls (ACP `tool_call` and `tool_call_update`).
//!
//! Each tool call stays in `running` (shown in the live area above the input,
//! updating in place) until it finishes. Consecutive completed `read` or
//! `search` calls accumulate in `pending_group` (shown live and committed as a
//! single summary line when the group ends); all other calls commit directly
//! to the transcript with their final status mark and folded output. Active
//! calls also feed the live working status line and permission metadata.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::diff_files::{ChangedFile, Source};
use super::format_ui::{format_display_path, format_title_paths, sanitize_agent_text};
use super::tool_render::{finished_tool_entries, grouped_tool_entry, has_diff_content};

/// Returns true for tool kinds that fold into consecutive summary lines.
pub fn is_groupable_kind(kind: &str) -> bool {
    matches!(kind, "read" | "search")
}

/// A tool call's ACP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    InProgress,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl ToolStatus {
    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "paused" => Some(Self::Paused),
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
    pub cancellable: bool,
    pub metadata: Value,
    pub(super) operation_failed: bool,
    pub(super) activity: Option<super::tool_activity::Activity>,
    pub(super) patch: super::tool_content::ContentState,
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
            cancellable: false,
            metadata: Value::Null,
            activity: None,
            operation_failed: false,
            patch: Default::default(),
        }
    }

    /// A tool call built from a `tool_call` or a permission request's
    /// `toolCall`.
    pub fn from_update(update: &Value) -> Self {
        let mut call = Self::new(update["toolCallId"].as_str().unwrap_or_default());
        call.apply(update);
        call
    }

    pub fn line(&self) -> ToolLine {
        self.line_for(None, None)
    }

    /// Formats the tool line with cwd/`~`-relative paths and omits `location`
    /// when `title` already contains it.
    pub fn line_for(&self, cwd: Option<&Path>, home: Option<&Path>) -> ToolLine {
        let verb = kind_verb(&self.kind);
        let title = match cwd {
            Some(base) => format_title_paths(&self.kind, &self.title, base, home),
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
            Value::String(s) => Some(sanitize_agent_text(s)),
            Value::Array(parts) => Some(sanitize_agent_text(
                &parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            )),
            _ => None,
        };
        command.filter(|c| !c.is_empty()).or_else(|| self.locations.first().cloned())
    }

    /// Short present-tense label for the live working status line above the input
    /// (e.g. `Reading src/foo.c`, `Running: make test`, `Editing x.rs`).
    pub fn working_label(&self) -> String {
        if self.activity.is_some() {
            return self.visible_line(None, None).map(|line| line.title).unwrap_or_default();
        }
        if self.status == ToolStatus::Paused {
            return format!("Paused · {}", self.title);
        }
        let strip_prefix_ci = |s: &str, prefixes: &[&str]| -> String {
            let trimmed = s.trim();
            for p in prefixes {
                if trimmed.len() > p.len() && trimmed.get(..p.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(p)) {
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
pub(super) fn location_text(loc: &Value) -> Option<String> {
    let path = sanitize_agent_text(loc["path"].as_str()?);
    Some(match loc["line"].as_u64() {
        Some(line) => format!("{path}:{line}"),
        None => path,
    })
}

/// One content item as text: its text, a diff's summary, or a terminal's ID.
fn content_body(c: &Value) -> String {
    match c["type"].as_str() {
        Some("diff") => diff_summary(c),
        Some("session") => format!("session {}", c["sessionId"].as_str().unwrap_or("?")),
        Some("terminal") => format!("terminal {}", c["terminalId"].as_str().unwrap_or("?")),
        _ => match c["content"]["text"].as_str() {
            Some(text) => text.to_string(),
            None => format!("[{}]", c["content"]["type"].as_str().unwrap_or("content")),
        },
    }
}

/// Text for the detailed transcript, including changes without a patch.
pub fn diff_summary(c: &Value) -> String {
    ChangedFile::content(c)
        .iter()
        .map(|file| file.summary_at(&file.path))
        .collect::<Vec<_>>()
        .join("\n")
}

impl ChangedFile {
    pub(super) fn summary_at(&self, path: &str) -> String {
        match self.source {
            Source::Metadata => format!("{path} · {}", self.description()),
            Source::GitPatch => format!("+{} −{} {path} · {}", self.diff.added, self.diff.removed, self.description()),
            _ => format!("+{} −{} {path}", self.diff.added, self.diff.removed),
        }
    }
}

/// The session's tool calls: those still running (live in-place above input),
/// any pending completed group of the same kind, and the last printed state.
#[derive(Debug, Default)]
pub struct Tools {
    running: Vec<ToolCall>,
    captures: super::tool_activity::Captures,
    printed: HashMap<String, ToolCall>,
    pending_group: Vec<ToolCall>,
    last_output: Option<String>,
    output_text: std::sync::OnceLock<(String, String)>,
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
        let id = update["toolCallId"].as_str().unwrap_or_default();
        if let Some(pos) = self.pending_group.iter().position(|c| c.id == id) {
            self.pending_group[pos].apply(update);
            self.captures.observe(&mut self.pending_group[pos]);
            let updated = self.pending_group[pos].clone();
            self.note_output(&updated);
            if updated.status == ToolStatus::Completed
                && updated.activity.is_none()
                && !has_diff_content(&updated)
                && is_groupable_kind(&updated.kind)
            {
                return Vec::new();
            }
            self.pending_group.remove(pos);
            if updated.status.ended() {
                let mut out = self.flush_group();
                out.extend(self.print(updated));
                return out;
            }
            self.running.push(updated);
            return Vec::new();
        }
        let mut call = ToolCall::from_update(update);
        self.captures.observe(&mut call);
        self.running.retain(|c| c.id != call.id);
        self.printed.remove(&call.id);
        self.note_output(&call);
        if call.status.ended() {
            return self.finish_call(call);
        }
        let keep_group = is_groupable_kind(&call.kind)
            && self.pending_group.first().is_some_and(|f| f.kind == call.kind);
        let out = if keep_group { Vec::new() } else { self.flush_group() };
        self.running.push(call);
        out
    }

    /// A `tool_call_update`: changes the tool call; groups/prints it when it ends.
    pub fn update(&mut self, update: &Value) -> Vec<TranscriptEntry> {
        let id = update["toolCallId"].as_str().unwrap_or_default();
        if let Some(pos) = self.running.iter().position(|c| c.id == id) {
            let call = &mut self.running[pos];
            call.apply(update);
            self.captures.observe(call);
            if !call.content.is_empty() {
                self.last_output = Some(id.to_string());
                self.output_text.take();
            }
            if call.status.ended() {
                let complete = self.running.remove(pos);
                return self.finish_call(complete);
            }
            return Vec::new();
        }
        if let Some(pos) = self.pending_group.iter().position(|c| c.id == id) {
            self.pending_group[pos].apply(update);
            self.captures.observe(&mut self.pending_group[pos]);
            let updated = self.pending_group[pos].clone();
            self.note_output(&updated);
            if updated.status == ToolStatus::Completed
                && updated.activity.is_none()
                && !has_diff_content(&updated)
                && is_groupable_kind(&updated.kind)
            {
                return Vec::new();
            }
            self.pending_group.remove(pos);
            if updated.status.ended() {
                let mut out = self.flush_group();
                out.extend(self.print(updated));
                return out;
            }
            self.running.push(updated);
            return Vec::new();
        }
        let previous = self.printed.remove(id);
        let was_printed = previous.is_some();
        let mut call = previous.unwrap_or_else(|| ToolCall::new(id));
        let prev_status = call.status;
        call.apply(update);
        self.captures.observe(&mut call);
        self.note_output(&call);
        // Never print a second time after Esc already committed it as Cancelled.
        if was_printed && prev_status == ToolStatus::Cancelled {
            call.status = ToolStatus::Cancelled;
            self.printed.insert(id.to_string(), call);
            return Vec::new();
        }
        if was_printed && prev_status == call.status {
            self.printed.insert(id.to_string(), call);
            return Vec::new();
        }
        if call.status.ended() || was_printed {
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
            if let Some(line) = c.visible_line(self.cwd(), self.home()) {
                out.push(TranscriptEntry::Tool(line));
            }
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

    /// Consecutive completed `read`/`search` calls waiting to commit as a group.
    pub fn pending_group(&self) -> &[ToolCall] {
        &self.pending_group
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
        let call = self.get(self.last_output.as_deref()?)?;
        if call.activity.is_some() || call.content.is_empty() {
            return None;
        }
        Some(self.output_text.get_or_init(|| (call.title.clone(), call.output_text())))
    }

    fn note_output(&mut self, call: &ToolCall) {
        if !call.content.is_empty() {
            self.last_output = Some(call.id.clone());
            self.output_text.take();
        }
    }

    fn finish_call(&mut self, call: ToolCall) -> Vec<TranscriptEntry> {
        if call.status != ToolStatus::Completed
            || call.activity.is_some()
            || has_diff_content(&call)
            || !is_groupable_kind(&call.kind)
        {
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
#[path = "tools_tests.rs"]
mod tests;
