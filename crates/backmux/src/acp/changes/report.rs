//! Normalize complete text, completed tool inputs and structured ACP
//! changes. A hunk describes part of a file and never supplies a full side.
use super::patch;
use crate::agent_text::sanitize_agent_text;
use crate::diff::{diff_text, FileDiff};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Text,
    ToolInput,
    GitPatch,
    Metadata,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub(crate) revision: u64,
    pub old: Option<String>,
    pub new: String,
    pub diff: FileDiff,
    pub source: Source,
    pub operation: String,
    pub old_path: Option<String>,
    pub file_type: Option<String>,
    pub mime_type: Option<String>,
    pub latest_only: bool,
    // A local review can reconstruct the baseline from these earlier replacements.
    pub(crate) earlier_inputs: Vec<(Option<String>, String)>,
}

#[derive(Debug, Default)]
pub(super) struct Edit {
    pub path: String,
    pub operation: String,
    pub old_path: Option<String>,
    pub file_type: Option<String>,
    pub mime_type: Option<String>,
    pub patch: Option<FileDiff>,
    pub old: Option<String>,
    pub new: Option<String>,
    pub inferred: bool,
}

/// Keep terminal instructions out of a displayed path. Do not concatenate
/// physical lines into another path.
pub(super) fn label(raw: &str) -> String {
    sanitize_agent_text(raw).replace('\n', "\\n")
}

impl Edit {
    pub fn parse(item: &Value) -> Vec<Self> {
        if item["type"] != "diff" {
            return vec![];
        }
        if let Some(changes) = item["changes"].as_array() {
            let mut sections = patch::parse(&item["patch"]);
            return changes
                .iter()
                .filter_map(|change| {
                    let raw = change["path"].as_str().filter(|s| !s.is_empty())?;
                    let operation = change["operation"].as_str().unwrap_or("change");
                    let from = change["oldPath"].as_str();
                    let patch = sections
                        .remove(raw)
                        .and_then(|section| section.matching(operation, raw, from));
                    Some(Self {
                        path: label(raw),
                        operation: label(operation),
                        old_path: from.map(label),
                        file_type: change["fileType"].as_str().map(label),
                        mime_type: change["mimeType"].as_str().map(label),
                        patch,
                        ..Self::default()
                    })
                })
                .collect();
        }
        let (Some(path), Some(new)) = (item["path"].as_str(), item["newText"].as_str()) else {
            return vec![];
        };
        if path.is_empty() {
            return vec![];
        }
        let old = item["oldText"].as_str().map(str::to_owned);
        vec![Self {
            path: label(path),
            operation: if old.is_none() { "add" } else { "modify" }.into(),
            old,
            new: Some(new.into()),
            ..Self::default()
        }]
    }
}

impl ChangedFile {
    pub(super) fn project(edits: &[&Edit]) -> Self {
        let first = edits[0];
        let (last, earlier) = edits.split_last().unwrap();
        let last = *last;
        static NEXT: crate::AtomicU64 = crate::AtomicU64::new(1);
        let net_text =
            first.new.is_some() && last.new.is_some() && !first.inferred && !last.inferred;
        let base = if net_text { first } else { last };
        let old = base.old.clone();
        let (source, diff) = if let Some(text) = &last.new {
            (
                if last.inferred {
                    Source::ToolInput
                } else {
                    Source::Text
                },
                diff_text(old.as_deref(), text),
            )
        } else if let Some(patch) = &last.patch {
            (Source::GitPatch, patch.clone())
        } else {
            (Source::Metadata, FileDiff::default())
        };
        Self {
            path: last.path.clone(),
            revision: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            old,
            new: last.new.clone().unwrap_or_default(),
            diff,
            source,
            operation: base.operation.clone(),
            old_path: last.old_path.clone(),
            file_type: last.file_type.clone(),
            mime_type: last.mime_type.clone(),
            latest_only: !net_text && !earlier.is_empty(),
            earlier_inputs: if last.inferred && last.old.is_some() {
                earlier
                    .iter()
                    .rev()
                    .take_while(|e| e.inferred && e.new.is_some())
                    .map(|e| (e.old.clone(), e.new.clone().unwrap()))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    pub(crate) fn content(item: &Value) -> Vec<Self> {
        Edit::parse(item)
            .iter()
            .map(|edit| Self::project(&[edit]))
            .collect()
    }

    pub fn has_text(&self) -> bool {
        matches!(self.source, Source::Text | Source::ToolInput)
    }

    pub fn operation_label(&self) -> &'static str {
        match self.operation.as_str() {
            "add" => "Added",
            "modify" => "Modified",
            "move" => "Moved",
            "copy" => "Copied",
            "delete" => "Deleted",
            _ => "Changed",
        }
    }

    pub fn description(&self) -> String {
        let mut text = self.operation_label().to_owned();
        if let Some(from) = &self.old_path {
            text += " from ";
            let separator = if self.path.contains('/') { '/' } else { '\\' };
            let short = self.path.rsplit_once(separator).and_then(|(dir, _)| {
                let (old_dir, name) = from.rsplit_once(separator)?;
                (!dir.is_empty() && dir == old_dir && !name.is_empty()).then_some(name)
            });
            text += short.unwrap_or(from);
        }
        if let Some(kind) = &self.file_type {
            text += " · ";
            text += kind;
        }
        if self.latest_only {
            text += " · Latest change";
        }
        if self.source == Source::Metadata {
            text += " · No text patch";
        }
        text
    }
}
