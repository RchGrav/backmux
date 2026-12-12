//! The files that the session changed, from every ACP diff content item seen
//! in tool calls (live and replayed). Each path keeps the first old text and
//! the latest new text, so its diff is the session's net change to the file.

use serde_json::Value;

use super::diff::{diff_text, FileDiff};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub(super) revision: u64,
    /// The text before the first change; `None` for a file the session
    /// created.
    pub old: Option<String>,
    pub new: String,
    pub diff: FileDiff,
}

/// The session's changed files, in the order of their first change.
#[derive(Debug, Default)]
pub struct SessionDiffs {
    files: Vec<ChangedFile>,
}

impl SessionDiffs {
    pub fn files(&self) -> &[ChangedFile] {
        &self.files
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Records the diff items of a `tool_call` or `tool_call_update`.
    pub fn note(&mut self, update: &Value) {
        for item in update["content"].as_array().into_iter().flatten() {
            if item["type"] != "diff" {
                continue;
            }
            let (Some(raw_path), Some(new)) = (item["path"].as_str(), item["newText"].as_str()) else {
                continue;
            };
            let path = super::format_ui::sanitize_agent_text(raw_path);
            self.change(&path, item["oldText"].as_str(), new);
        }
    }

    fn change(&mut self, path: &str, old: Option<&str>, new: &str) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let revision = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        match self.files.iter_mut().find(|f| f.path == path) {
            Some(file) => {
                if file.new != new {
                    file.revision = revision;
                    file.new = new.to_string();
                    file.diff = diff_text(file.old.as_deref(), new);
                }
            }
            None => self.files.push(ChangedFile {
                revision,
                path: path.to_string(),
                old: old.map(str::to_string),
                new: new.to_string(),
                diff: diff_text(old, new),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn edit(path: &str, old: Option<&str>, new: &str) -> Value {
        json!({"toolCallId": "t", "content": [
            {"type": "content", "content": {"type": "text", "text": "ignored"}},
            {"type": "diff", "path": path, "oldText": old, "newText": new}]})
    }

    #[test]
    fn edits_to_one_file_net_out_from_its_first_old_text() {
        let mut d = SessionDiffs::default();
        d.note(&edit("a.rs", Some("one\ntwo\nthree\n"), "one\nTWO\nthree\n"));
        d.note(&edit("b.rs", None, "new\n"));
        d.note(&edit("a.rs", Some("one\nTWO\nthree\n"), "one\nTWO\nthree\nfour\n"));
        let files = d.files();
        assert_eq!(files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
        assert_eq!((files[0].diff.added, files[0].diff.removed), (2, 1));
        assert_eq!(files[0].old.as_deref(), Some("one\ntwo\nthree\n"));
        assert_eq!((files[1].diff.added, files[1].diff.removed), (1, 0));
        assert_eq!(files[1].old, None);
        // An edit that undoes the others leaves the file with no change.
        d.note(&edit("a.rs", Some("one\nTWO\nthree\nfour\n"), "one\ntwo\nthree\n"));
        assert_eq!((d.files()[0].diff.added, d.files()[0].diff.removed), (0, 0));
    }

    #[test]
    fn items_without_a_path_or_new_text_are_skipped() {
        let mut d = SessionDiffs::default();
        d.note(&json!({"content": [{"type": "diff", "oldText": "a"}, {"type": "terminal", "terminalId": "x"}]}));
        d.note(&json!({"status": "completed"}));
        assert!(d.is_empty());
    }
}
