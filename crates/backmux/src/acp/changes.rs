//! File changes for a broker session. Wire order fixes the position of
//! each tool's first diff. Chunks append, and snapshots replace that
//! tool's content without disturbing other tools or child sessions.
mod input;
mod moves;
mod patch;
mod report;
#[cfg(test)]
mod tests;

use super::{
    activity::Activities,
    error::AcpError,
    event_log::{EventDir, EventLog},
};
use report::Edit;
pub use report::{ChangedFile, Source};
use serde_json::Value;
use std::{collections::HashMap, sync::OnceLock};

#[derive(Default, Debug)]
struct Tool {
    input: input::Input,
    explicit: bool,
    failed: bool,
    slot: Option<usize>,
}

#[derive(Default, Debug)]
pub struct SessionDiffs {
    tools: HashMap<(String, String), Tool>,
    reports: Vec<Vec<Edit>>,
    files: OnceLock<Vec<ChangedFile>>,
}

impl SessionDiffs {
    /// Group reports by path while preserving the order of edits.
    /// Reading a whole log computes each displayed diff once.
    pub fn files(&self) -> &[ChangedFile] {
        self.files.get_or_init(|| {
            let mut positions = HashMap::<&str, usize>::new();
            let mut groups = Vec::<Vec<&Edit>>::new();
            for edit in self.reports.iter().flatten() {
                if let Some(&i) = positions.get(edit.path.as_str()) {
                    groups[i].push(edit);
                } else {
                    positions.insert(&edit.path, groups.len());
                    groups.push(vec![edit]);
                }
            }
            groups
                .into_iter()
                .map(|edits| ChangedFile::project(&edits))
                .collect()
        })
    }

    pub fn is_empty(&self) -> bool {
        self.files().is_empty()
    }

    pub fn note(&mut self, update: &Value) {
        self.note_in("", update);
    }

    pub(crate) fn note_in(&mut self, sid: &str, update: &Value) {
        let kind = update["sessionUpdate"].as_str();
        if !matches!(
            kind,
            None | Some("tool_call" | "tool_call_update" | "tool_call_content_chunk")
        ) {
            return;
        }
        let append = kind == Some("tool_call_content_chunk");
        let content = &update["content"];
        let items = if append {
            std::slice::from_ref(content)
        } else {
            content.as_array().map(Vec::as_slice).unwrap_or_default()
        };
        let changes: Vec<_> = items.iter().flat_map(Edit::parse).collect();
        let id = update["toolCallId"].as_str().filter(|s| !s.is_empty());
        // A completed tool call can still report an unsuccessful operation.
        let failed = update["status"] == "failed" || update["rawOutput"]["success"] == false;
        // Standalone content items have no wire identity to revise.
        if id.is_none() || (kind.is_none() && !changes.is_empty()) {
            if !failed && !changes.is_empty() {
                self.reports.push(changes);
                self.files.take();
            }
            return;
        }
        let key = (sid.to_owned(), id.unwrap().to_owned());
        if append && changes.is_empty() && !failed {
            return;
        }
        let tool = self.tools.entry(key).or_default();
        if failed {
            tool.failed = true;
            if let Some(slot) = tool.slot {
                self.reports[slot].clear();
                self.files.take();
            }
        }
        if tool.failed {
            return;
        }
        let mut edits = changes;
        let mut extend = append && tool.explicit;
        if !edits.is_empty() {
            tool.input = Default::default();
            tool.explicit = true;
        } else if tool.explicit {
            if !update
                .get("content")
                .is_some_and(|v| v.is_array() || v.is_null())
            {
                return;
            }
        } else {
            tool.input.update(update);
            edits.extend(tool.input.completed());
            extend = false;
        }
        if tool.slot.is_none() && edits.is_empty() {
            return;
        }
        let slot = *tool.slot.get_or_insert_with(|| {
            self.reports.push(Vec::new());
            self.reports.len() - 1
        });
        if extend {
            self.reports[slot].extend(edits);
        } else {
            self.reports[slot] = edits;
        }
        self.files.take();
    }

    /// A new segment may reuse every session and tool ID of its predecessor.
    pub(crate) fn read_segment(
        &mut self,
        path: &std::path::Path,
    ) -> Result<Option<String>, AcpError> {
        self.tools.clear();
        let mut root: Option<String> = None;
        let mut activities = Activities::default();
        EventLog::stream_from(path, 0, |event| {
            if root.is_none() {
                root = event.session_marker().map(str::to_owned);
            }
            if event.dir != EventDir::A2c || event.msg["method"] != "session/update" {
                return true;
            }
            let params = &event.msg["params"];
            let sid = params["sessionId"].as_str().unwrap_or_default();
            if !sid.is_empty()
                && root.as_ref().is_some_and(|id| id != sid)
                && activities.child(sid).is_none()
            {
                return true;
            }
            let update = &params["update"];
            match update["sessionUpdate"].as_str() {
                Some("subagent_update" | "state_update") => activities.observe(sid, update),
                Some("tool_call" | "tool_call_update" | "tool_call_content_chunk") => {
                    self.note_in(sid, update)
                }
                _ => {}
            }
            true
        })?;
        self.tools.clear();
        Ok(root)
    }
}
