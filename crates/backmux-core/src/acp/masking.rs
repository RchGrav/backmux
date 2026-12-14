//! Mask each ACP text or terminal stream independently. A partial credential
//! can span updates with unrelated traffic between them. Protocol requests
//! must still reach the controller while a prefix is pending.
pub(crate) mod history;
use crate::vault::mask::{mask_json_value, MaskStream, SecretMasker};
use base64::prelude::*;
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Eq, PartialEq, Ord, PartialOrd)]
struct Channel {
    session: String,
    kind: String,
    id: Option<String>,
}

impl Channel {
    fn parse(msg: &Value) -> Option<Self> {
        if msg["method"] != "session/update" {
            return None;
        }
        let params = &msg["params"];
        let update = &params["update"];
        let name = update["sessionUpdate"].as_str()?;
        let kind = name.strip_suffix("_chunk").unwrap_or(name);
        let (kind, id) = match kind {
            "agent_message" | "agent_thought" | "user_message" | "session_message" => {
                (kind, update["messageId"].as_str())
            }
            "tool_call_content" | "tool_call_update" | "tool_call" => {
                ("tool_call_content", update["toolCallId"].as_str())
            }
            "terminal_output" | "terminal_update" => {
                ("terminal_output", update["terminalId"].as_str())
            }
            _ => return None,
        };
        Some(Self {
            session: params["sessionId"].as_str()?.into(),
            kind: kind.into(),
            id: id.map(str::to_owned),
        })
    }

    fn terminal(&self) -> bool {
        self.kind == "terminal_output"
    }

    fn resets(&self, msg: &Value) -> bool {
        let u = &msg["params"]["update"];
        if self.terminal() {
            u.get("output").is_some()
        } else if self.kind == "tool_call_content" {
            u["sessionUpdate"] != "tool_call_content_chunk" && u.get("content").is_some()
        } else {
            u["sessionUpdate"] == self.kind && u.get("content").is_some()
        }
    }

    fn visit(&self, msg: &mut Value, mut apply: impl FnMut(&[u8]) -> Option<Vec<u8>>) {
        fn text(content: &mut Value, apply: &mut impl FnMut(&[u8]) -> Option<Vec<u8>>) {
            match content {
                Value::Array(parts) => {
                    for part in parts {
                        text(part, apply);
                    }
                }
                Value::String(value) => {
                    if let Some(bytes) = apply(value.as_bytes()) {
                        *value = String::from_utf8_lossy(&bytes).into_owned();
                    }
                }
                Value::Object(block) => {
                    if block.get("type").is_some_and(|kind| kind == "content") {
                        if let Some(inner) = block.get_mut("content") {
                            text(inner, apply);
                        }
                    } else if let Some(field) = block.get_mut("text") {
                        text(field, apply);
                    }
                }
                _ => {}
            }
        }
        let snapshot = self.resets(msg);
        let update = &mut msg["params"]["update"];
        if self.terminal() {
            let data = if snapshot {
                update["output"].get_mut("data")
            } else {
                update.get_mut("data")
            };
            if let Some(Value::String(data)) = data {
                if let Ok(bytes) = BASE64_STANDARD.decode(data.as_bytes()) {
                    if let Some(masked) = apply(&bytes) {
                        *data = BASE64_STANDARD.encode(masked);
                    }
                }
            }
        } else if let Some(block) = update.get_mut("content") {
            text(block, &mut apply);
        } else if let Some(field) = update.get_mut("text") {
            text(field, &mut apply);
        }
    }

    fn update(&self, bytes: Vec<u8>) -> Value {
        let mut u = json!({"sessionUpdate":format!("{}_chunk",self.kind)});
        if self.terminal() {
            u["data"] = json!(BASE64_STANDARD.encode(bytes));
            u["terminalId"] = json!(self.id);
        } else if self.kind == "tool_call_content" {
            u["toolCallId"] = json!(self.id);
            u["content"] = json!({"type":"content","content":{"type":"text","text":String::from_utf8_lossy(&bytes)}});
        } else {
            u["content"] = json!({"type":"text", "text":String::from_utf8_lossy(&bytes)});
            if let Some(id) = &self.id {
                u["messageId"] = json!(id);
            }
        }
        json!({"jsonrpc":"2.0","method":"session/update",
               "params":{"sessionId":self.session,"update":u}})
    }
}

#[derive(Default)]
pub(crate) struct Output {
    masker: Arc<SecretMasker>,
    pending: BTreeMap<Channel, MaskStream>,
}

impl Output {
    pub fn new(masker: Arc<SecretMasker>) -> Self {
        Self {
            masker,
            pending: BTreeMap::new(),
        }
    }

    pub fn masker(&self) -> &SecretMasker {
        &self.masker
    }

    pub fn lines(&mut self, line: &str) -> Vec<String> {
        if self.masker.is_empty() {
            return vec![line.to_owned()];
        }
        match serde_json::from_str(line) {
            Ok(msg) => self.messages(msg).map(|m| m.to_string()).collect(),
            Err(_) => vec![self.masker.mask_str(line)],
        }
    }

    // Yield held text before the event that closes the stream. Ordinary
    // updates keep their own annotations and identifiers.
    fn flush(&mut self, close: impl Fn(&Channel) -> bool) -> Vec<Value> {
        let mut updates = Vec::new();
        self.pending.retain(|key, stream| {
            if !close(key) {
                return true;
            }
            let tail = stream.finish();
            if !tail.is_empty() {
                let mut value = key.update(tail);
                mask_json_value(&mut value, &self.masker);
                updates.push(value);
            }
            false
        });
        updates
    }

    pub fn finish(&mut self) -> Vec<Value> {
        self.flush(|_| true)
    }

    pub fn messages(&mut self, msg: Value) -> impl Iterator<Item = Value> {
        let (pending, msg) = self.prepare(msg);
        pending.into_iter().chain([msg])
    }

    pub(super) fn prepare(&mut self, mut msg: Value) -> (Vec<Value>, Value) {
        let mut before = Vec::new();
        if !self.masker.is_empty() {
            let params = &msg["params"];
            let u = &params["update"];
            if msg.get("error").is_some()
                || msg["result"].get("stopReason").is_some()
                || msg["result"].get("sessionId").is_some()
            {
                before = self.finish();
            } else if u["sessionUpdate"] == "state_update" && u["state"] == "idle" {
                before = self.flush(|key| params["sessionId"] == key.session);
            } else if let Some(key) = Channel::parse(&msg) {
                let end = key.terminal() && u["exitStatus"].is_object()
                    || key.kind == "tool_call_content"
                        && matches!(
                            u["status"].as_str(),
                            Some("completed" | "cancelled" | "failed")
                        );
                let reset = key.resets(&msg);
                if reset {
                    self.pending.remove(&key);
                }
                if end && !reset {
                    before = self.flush(|k| k == &key);
                }
                key.visit(&mut msg, |bytes| Some(self.bytes(&key, bytes, end)));
            }
            mask_json_value(&mut msg, &self.masker);
        }
        (before, msg)
    }

    fn bytes(&mut self, key: &Channel, input: &[u8], end: bool) -> Vec<u8> {
        let mut stream = self
            .pending
            .remove(key)
            .unwrap_or_else(|| MaskStream::new(self.masker.clone()));
        let mut bytes = stream.push(input);
        if end {
            bytes.extend(stream.finish());
        } else if stream.has_tail() {
            // An agent can open arbitrarily many named streams. Omit a
            // possible prefix if its channel cannot be retained.
            if self.pending.len() < 256
                && key.session.len() + key.id.as_ref().map_or(0, String::len) <= 4096
            {
                self.pending.insert(key.clone(), stream);
            } else if !stream.pending().is_empty() {
                bytes.extend_from_slice(b"[masked]");
            }
        }
        bytes
    }
}

#[cfg(test)]
mod tests;
