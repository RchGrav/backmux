//! Text projections of ACP messages. IDs belong to one role and session.
//! Arrival order fixes each message's position, even when it starts empty.
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Role {
    User,
    Agent,
    Thought,
    Session,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Change {
    Keep,
    Append(String),
    Replace(String),
}

pub(crate) struct Message<'a> {
    pub role: Role,
    pub id: Option<&'a str>,
    pub change: Change,
}

impl<'a> Message<'a> {
    pub fn parse(update: &'a Value) -> Option<Self> {
        let name = update["sessionUpdate"].as_str()?;
        let (base, chunk) = name
            .strip_suffix("_chunk")
            .map_or((name, false), |s| (s, true));
        let role = match base {
            "user_message" => Role::User,
            "agent_message" => Role::Agent,
            "agent_thought" => Role::Thought,
            "session_message" => Role::Session,
            _ => return None,
        };
        let change = if chunk {
            Change::Append(content_text(update.get("content").unwrap_or(update)))
        } else if let Some(content) = update.get("content") {
            Change::Replace(content_text(content))
        } else {
            Change::Keep
        };
        Some(Self {
            role,
            id: update["messageId"].as_str(),
            change,
        })
    }
}

/// Retain the type of non-text content without printing its binary data.
pub(crate) fn content_text(block: &Value) -> String {
    if let Some(blocks) = block.as_array() {
        return blocks.iter().map(content_text).collect();
    }
    if let Some(text) = block["text"].as_str().or_else(|| block.as_str()) {
        return text.to_string();
    }
    match block["type"].as_str() {
        Some("resource_link") => format!("[{}]", block["name"].as_str().unwrap_or("resource")),
        Some(kind) => format!("[{kind}]"),
        None => String::new(),
    }
}

#[derive(Default)]
pub(crate) struct Answer {
    positions: HashMap<String, usize>,
    parts: Vec<String>,
    bytes: usize,
    pub truncated: bool,
}

impl Answer {
    /// Returns true for an agent message. Only the caller's session belongs here.
    pub fn update(&mut self, update: &Value, capacity: usize) -> bool {
        let Some(Message {
            role: Role::Agent,
            id,
            change,
        }) = Message::parse(update)
        else {
            return false;
        };
        if self.truncated {
            return true;
        }
        let index = match id {
            Some(key) => {
                if let Some(&position) = self.positions.get(key) {
                    position
                } else {
                    // The key and entry overhead also count against a bounded
                    // caller's budget, even for a metadata-only update.
                    self.bytes = self.bytes.saturating_add(key.len() + 64);
                    if self.bytes > capacity {
                        self.truncated = true;
                        return true;
                    }
                    self.positions.insert(key.into(), self.parts.len());
                    self.parts.len()
                }
            }
            None => self.parts.len().saturating_sub(1),
        };
        if index == self.parts.len() {
            self.parts.push(String::new());
        }
        let part = &mut self.parts[index];
        let mut value = match change {
            Change::Keep => return true,
            Change::Append(s) => s,
            Change::Replace(s) => {
                self.bytes -= part.len();
                part.clear();
                s
            }
        };
        if value.len() > capacity.saturating_sub(self.bytes) {
            self.truncated = true;
            let mut end = capacity.saturating_sub(self.bytes);
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            value.truncate(end);
        }
        self.bytes += value.len();
        part.push_str(&value);
        true
    }

    pub fn last_message(&self) -> &str {
        self.parts.last().map_or("", String::as_str)
    }

    pub fn text(&self) -> String {
        self.parts.concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chunks_create_messages_and_replacements_keep_their_original_positions() {
        let mut answer = Answer::default();
        for update in [
            json!({"sessionUpdate":"agent_message","messageId":"1"}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"2","content":{"text":"draft"}}),
            json!({"sessionUpdate":"agent_thought","messageId":"2","content":[{"text":"omit"}]}),
            json!({"sessionUpdate":"agent_message","messageId":"2","content":[{"text":"final"}]}),
            json!({"sessionUpdate":"agent_message","messageId":"2"}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"1","content":{"text":"first "}}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"2","content":{"text":"."}}),
            json!({"sessionUpdate":"agent_message","messageId":"3","content":[{"text":"discard"}]}),
            json!({"sessionUpdate":"agent_message","messageId":"3","content":null}),
        ] {
            answer.update(&update, usize::MAX);
        }
        assert_eq!(answer.text(), "first final.");
        assert_eq!(answer.last_message(), "");
        assert!(!answer.truncated);
    }

    #[test]
    fn v1_chunks_stop_at_a_character_boundary_when_bounded() {
        let mut answer = Answer::default();
        for part in ["Hi", "你好"] {
            answer.update(
                &json!({"sessionUpdate":"agent_message_chunk","content":{"text":part}}),
                6,
            );
        }
        assert_eq!(answer.text(), "Hi你");
        assert_eq!(answer.last_message(), "Hi你");
        assert!(answer.truncated);
    }
}
