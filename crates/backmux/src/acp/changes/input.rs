//! Infer edits from completed calls for adapters that send no diff.
use super::report::{label, Edit};
use serde_json::Value;

#[derive(Default, Debug)]
pub(super) struct Input {
    edit: bool,
    moves: super::moves::Calls,
    completed: bool,
    location: Option<String>,
    path: Option<String>,
    old: Option<String>,
    new: Option<String>,
}

impl Input {
    pub fn update(&mut self, update: &Value) {
        self.moves.update(update);
        if let Some(kind) = update["kind"].as_str() {
            self.edit = kind == "edit";
        }
        if let Some(status) = update["status"].as_str() {
            self.completed = status == "completed";
        }
        if let Some(locations) = update.get("locations") {
            self.location = locations[0]["path"]
                .as_str()
                .or_else(|| locations[0].as_str())
                .map(label);
        }
        if let Some(raw) = update.get("rawInput") {
            let string = |keys: &[&str]| keys.iter().find_map(|k| raw[*k].as_str());
            self.path = string(&["filePath", "file_path", "path"])
                .filter(|p| !p.is_empty())
                .map(label);
            self.old = string(&["oldString", "old_string", "old_str", "oldText", "old_text"])
                .map(str::to_owned);
            self.new = string(&[
                "content",
                "newText",
                "file_text",
                "newString",
                "new_string",
                "new_str",
                "new_text",
            ])
            .map(str::to_owned);
        }
    }

    pub fn completed(&self) -> impl Iterator<Item = Edit> + '_ {
        self.edit()
            .into_iter()
            .chain(self.moves.completed().filter(|_| self.completed))
    }

    fn edit(&self) -> Option<Edit> {
        if !self.edit || !self.completed {
            return None;
        }
        let path = self
            .path
            .as_ref()
            .or(self.location.as_ref())
            .filter(|s| !s.is_empty())?;
        Some(Edit {
            path: path.clone(),
            operation: "modify".into(),
            inferred: true,
            old: self.old.clone(),
            new: self.new.clone(),
            ..Edit::default()
        })
    }
}
