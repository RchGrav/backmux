//! Apply ACP tool patches to the display state. The broker keeps the raw
//! messages. Adjacent text blocks form one stream, including split escapes.
use super::{
    format_ui::{sanitize_agent_text, AgentTextSanitizer},
    tools::{location_text, ToolCall, ToolStatus},
};
use serde_json::Value;

#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ContentState {
    sanitizer: AgentTextSanitizer,
    appended: Option<(usize, bool)>,
}

fn text_item(item: &Value) -> Option<&str> {
    (item["type"] == "content")
        .then(|| item["content"]["text"].as_str())
        .flatten()
}

impl ToolCall {
    pub fn apply(&mut self, update: &Value) {
        self.patch.appended = None;
        if update["sessionUpdate"] == "tool_call_content_chunk" {
            self.append(&update["content"]);
            return;
        }
        if let Some(title) = update.get("title") {
            self.title = sanitize_agent_text(title.as_str().unwrap_or("tool call"));
        }
        if let Some(kind) = update.get("kind") {
            self.kind = kind.as_str().unwrap_or("other").into();
        }
        if let Some(status) = update.get("status") {
            self.status = status
                .as_str()
                .and_then(ToolStatus::parse)
                .unwrap_or(ToolStatus::Pending);
        }
        if let Some(list) = update.get("locations") {
            self.locations = list
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(location_text)
                .collect();
        }
        if let Some(list) = update.get("content") {
            self.content.clear();
            self.patch.sanitizer.reset();
            for item in list.as_array().into_iter().flatten() {
                self.append(item);
            }
            self.patch.appended = None;
        }
        if let Some(input) = update.get("rawInput") {
            self.raw_input = input.clone();
        }
        if update.get("rawInput").is_some() || update.get("title").is_some() || update.get("kind").is_some() {
            if let Some(op) = super::tool_activity::classify(self) {
                self.activity = Some(op);
            }
        }
        if let Some(result) = update.get("rawOutput") {
            self.operation_failed = result["isError"] == true || result["status"] == "error"
                || ["exitCode", "exit_code"].iter()
                    .any(|key| result[*key].as_i64().is_some_and(|code| code != 0));
        }
        self.check_result();
        if let Some(caps) = update.get("capabilities") {
            self.cancellable = caps["cancel"].is_object();
        }
        if let Some(meta) = update.get("_meta") {
            crate::acp::activity::patch_meta(&mut self.metadata, meta);
        }
    }

    fn append(&mut self, item: &Value) {
        let Some(raw) = text_item(item) else {
            self.patch.sanitizer.reset();
            if item.is_object() {
                self.content.push(item.clone());
            }
            return;
        };
        let clean = self.patch.sanitizer.push(raw);
        let len = clean.len();
        if let Some(last) = self.content.last_mut() {
            if text_item(last).is_some() {
                if let Value::String(t) = &mut last["content"]["text"] {
                    t.push_str(&clean);
                    self.patch.appended = Some((len, false));
                    return;
                }
            }
        }
        self.patch.appended = Some((len, !self.content.is_empty()));
        self.content
            .push(serde_json::json!({"type":"content","content":{"type":"text","text":clean}}));
    }

    /// The detailed transcript can append this suffix without formatting
    /// or copying the entire command output on every chunk.
    pub(super) fn appended_text(&self) -> Option<(&str, bool)> {
        let (bytes, newline) = self.patch.appended?;
        let text = text_item(self.content.last()?)?;
        Some((&text[text.len() - bytes..], newline))
    }
}
