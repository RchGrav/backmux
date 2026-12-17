//! A terminal can only append to scrollback. Keep each message at its
//! original position in Ctrl-O, and replace an uncommitted line in place.
use super::{
    commands::TranscriptEntry,
    format_ui::{sanitize_agent_text, AgentTextSanitizer},
    session::{Effect, Session},
    transcript_view::{DetailItem, DetailedTranscript},
};
use crate::acp::messages::{Change, Message, Role};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug)]
struct Position {
    index: usize,
    sanitizer: AgentTextSanitizer,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Messages {
    positions: HashMap<(Option<String>, Role, String), Position>,
    echoed: HashSet<String>,
    waiting: Vec<(String, usize)>,
}

struct Edit {
    index: usize,
    text: String,
    replaced: bool,
}

impl DetailedTranscript {
    pub(super) fn child_message(&mut self, sid: &str, msg: Message, label: &str) {
        let id = msg.id.unwrap_or_default();
        self.edit(Some(sid), msg, id, false, label);
    }

    fn edit(
        &mut self,
        child: Option<&str>,
        msg: Message,
        id: &str,
        from_msg: bool,
        label: &str,
    ) -> Option<Edit> {
        let pos = self
            .messages
            .positions
            .entry((child.map(str::to_owned), msg.role, id.to_owned()))
            .or_insert_with(|| {
                let index = self.items.len();
                self.items.push(match msg.role {
                    _ if child.is_some() => DetailItem::Activity {
                        label: label.into(),
                        text: String::new(),
                    },
                    Role::Agent => DetailItem::AgentMessage(String::new()),
                    Role::User => DetailItem::UserPrompt {
                        text: String::new(),
                        from_msg,
                    },
                    Role::Thought => DetailItem::Reasoning(String::new()),
                    Role::Session => DetailItem::Activity {
                        label: label.into(),
                        text: String::new(),
                    },
                });
                Position {
                    index,
                    sanitizer: Default::default(),
                }
            });
        let current = match &mut self.items[pos.index] {
            DetailItem::AgentMessage(t)
            | DetailItem::Reasoning(t)
            | DetailItem::UserPrompt { text: t, .. }
            | DetailItem::Activity { text: t, .. } => t,
            _ => unreachable!("only message items are indexed here"),
        };
        let mut replaced = false;
        let text = match msg.change {
            Change::Keep => return None,
            Change::Replace(t) => {
                pos.sanitizer.reset();
                let text = pos.sanitizer.push(&t);
                if *current == text {
                    return None;
                }
                replaced = !current.is_empty();
                current.clear();
                text
            }
            Change::Append(t) => pos.sanitizer.push(&t),
        };
        current.push_str(&text);
        Some(Edit {
            index: pos.index,
            text,
            replaced,
        })
    }
}

impl Session {
    /// V2 reports every inserted prompt as an ordinary user message.
    /// Only its response ID identifies a local echo. Other clients may
    /// insert messages with identical content while the response is pending.
    pub(super) fn resolve_echo(&mut self, id: Option<&str>) -> Vec<Effect> {
        if !self.standard_v2 {
            return Vec::new();
        }
        let messages = &mut self.transcript.messages;
        if let Some(id) = id {
            messages.echoed.insert(id.to_string());
        }
        if self.prompts_running > 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (id, index) in messages.waiting.drain(..) {
            if messages.echoed.contains(&id) {
                continue;
            }
            if let DetailItem::UserPrompt { text, from_msg } = &self.transcript.items[index] {
                if !text.is_empty() {
                    out.extend(self.stream.select_message(Some(index), false));
                    out.extend(self.stream.user_chunk(text, *from_msg));
                    out.extend(self.stream.close());
                }
            }
        }
        if out.is_empty() {
            Vec::new()
        } else {
            vec![Effect::Print(out)]
        }
    }

    pub(super) fn receive_message(&mut self, msg: Message, params: &Value) -> Vec<TranscriptEntry> {
        let role = msg.role;
        let from_msg = params["_meta"]["backmux"]["msg"].is_object();
        if role == Role::User && !self.standard_v2 && self.prompts_running > 0 && !from_msg {
            return Vec::new();
        }
        let label = if role == Role::Session {
            let update = &params["update"];
            let from = update["senderSessionId"].as_str().unwrap_or("?");
            let to = update["recipientSessionId"].as_str().unwrap_or("?");
            sanitize_agent_text(&format!("Message from {from} to {to}"))
        } else {
            String::new()
        };
        let (index, text, replaced) = if let Some(id) = msg.id {
            let Some(Edit {
                index,
                text,
                replaced,
            }) = self.transcript.edit(None, msg, id, from_msg, &label)
            else {
                return Vec::new();
            };
            if role == Role::User && self.standard_v2 && !from_msg {
                let messages = &mut self.transcript.messages;
                if messages.echoed.contains(id) {
                    return Vec::new();
                }
                if self.prompts_running > 0 {
                    if !messages.waiting.iter().any(|(_, i)| *i == index) {
                        messages.waiting.push((id.to_owned(), index));
                    }
                    return Vec::new();
                }
            }
            (Some(index), text, replaced)
        } else {
            let raw = match msg.change {
                Change::Append(t) | Change::Replace(t) => t,
                Change::Keep => return Vec::new(),
            };
            let text = match role {
                Role::User => {
                    let t = self.stream.sanitize_user(&raw);
                    self.transcript.append_user_chunk(&t, from_msg);
                    t
                }
                Role::Agent => {
                    let t = self.stream.sanitize_agent(&raw);
                    self.transcript.append_agent_chunk(&t);
                    t
                }
                Role::Thought => {
                    let t = self.stream.sanitize_thought(&raw);
                    self.transcript.append_thought_chunk(&t);
                    t
                }
                Role::Session => sanitize_agent_text(&raw),
            };
            (None, text, false)
        };
        let mut out = self.flush_tool_group();
        out.extend(self.stream.select_message(index, replaced));
        if text.is_empty() {
            return out;
        }
        match role {
            Role::User => out.extend(self.stream.user_chunk(&text, from_msg)),
            Role::Agent => out.extend(self.stream.agent_chunk(&text)),
            Role::Thought => {
                self.turn.thought_seen();
                out.extend(self.stream.thought_chunk(&text));
            }
            Role::Session => {
                out.extend(self.stream.close());
                out.push(TranscriptEntry::Dim(label));
                out.extend(text.lines().map(|s| TranscriptEntry::Plain(s.into())));
                self.stream.note_tool_printed();
            }
        }
        out
    }
}
