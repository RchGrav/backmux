//! Project history contains user and assistant messages from one session.
//! A broker log includes the outgoing prompt, so ignore the adapter's echo.
use super::{records, CancelPipe, Path, Turn, Turns, Value};
use crate::acp::{
    event_log::{EventDir, EventLog},
    messages::{Change, Message, Role},
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Messages {
    positions: HashMap<(Role, String), usize>,
}

impl Messages {
    pub fn apply(
        &mut self,
        turns: &mut Turns,
        update: &Value,
        include_user: bool,
    ) -> Option<usize> {
        let message = Message::parse(update)?;
        let role = match message.role {
            Role::Agent => "assistant",
            Role::User if include_user => "user",
            _ => return None,
        };
        let Some(id) = message.id else {
            match message.change {
                Change::Keep => return None,
                Change::Append(text) => turns.chunk(role, &text),
                Change::Replace(text) => turns.add(role, &text),
            }
            return turns.0.len().checked_sub(1);
        };
        let index = self
            .positions
            .entry((message.role, id.to_owned()))
            .or_insert_with(|| {
                let pos = turns.0.len();
                turns.0.push(Turn {
                    role,
                    text: String::new(),
                });
                pos
            });
        let text = &mut turns.0[*index].text;
        match message.change {
            Change::Keep => return None,
            Change::Replace(replacement) => *text = replacement,
            Change::Append(suffix) => text.push_str(&suffix),
        }
        Some(*index)
    }
}

pub(super) fn broker(path: &Path, cancel: &CancelPipe, turns: &mut Turns) -> Result<(), String> {
    read(path, cancel, turns, None)
}

/// A preview applies the same replacements as history.read. Retain message
/// positions for late revisions, but release the text outside the visible tail.
pub(crate) fn preview(path: &Path, cancel: &CancelPipe, limit: usize) -> Result<Vec<Turn>, String> {
    let mut turns = Turns::default();
    read(path, cancel, &mut turns, Some(limit.max(1)))?;
    turns.0.retain(|t| !t.text.trim().is_empty());
    Ok(turns.0)
}

fn read(
    path: &Path,
    cancel: &CancelPipe,
    turns: &mut Turns,
    limit: Option<usize>,
) -> Result<(), String> {
    let mut session = None;
    let mut messages = Messages::default();
    let mut visible = std::collections::VecDeque::new();
    EventLog::stream_from(path, 0, |record| {
        if let Some(sid) = record.session_marker() {
            session = Some(sid.to_owned());
        }
        let msg = &record.msg;
        let before = turns.0.len();
        let mut changed = None;
        if record.dir == EventDir::C2a {
            if let Some(t) = records::extract_prompt_text(msg) {
                turns.add("user", &t);
                changed = (turns.0.len() > before).then_some(before);
            }
        } else if record.dir == EventDir::A2c
            && msg["method"] == "session/update"
            && session
                .as_ref()
                .is_none_or(|s| msg["params"]["sessionId"] == *s)
        {
            changed = messages.apply(turns, &msg["params"]["update"], false);
        }
        if let (Some(limit), Some(index)) = (limit, changed) {
            let text = &mut turns.0[index].text;
            if text.len() > 4096 {
                text.truncate(crate::agent_text::byte_limit(text, 4096));
                text.shrink_to_fit();
            }
            if text.trim().is_empty() {
                visible.retain(|&i| i != index);
            } else if !visible.contains(&index) {
                let at = visible.partition_point(|&i| i < index);
                visible.insert(at, index);
                if visible.len() > limit {
                    let i = visible.pop_front().unwrap();
                    turns.0[i].text = String::new();
                }
            }
        }
        !cancel.is_cancelled()
    })
    .map_err(|_| "Cannot read the broker log.")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn role_scoped_ids_keep_positions_across_interleaved_edits() {
        let mut turns = Turns::default();
        let mut messages = Messages::default();
        for update in [
            json!({"sessionUpdate":"user_message", "messageId":"1","content":[{"text":"status"}]}),
            json!({"sessionUpdate":"agent_thought_chunk","messageId":"1","content":{"text":"hidden"}}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"1","content":{"text":"draft"}}),
            json!({"sessionUpdate":"agent_message","messageId":"2","content":[{"text":"last"}]}),
            json!({"sessionUpdate":"agent_message","messageId":"1","content":[{"text":"revised"}]}),
            json!({"sessionUpdate":"agent_message_chunk","messageId":"1","content":{"text":"!"}}),
        ] {
            messages.apply(&mut turns, &update, true);
        }
        let text = turns.0.iter().map(|t| t.text.as_str()).collect::<Vec<_>>();
        assert_eq!(text, ["status", "revised!", "last"]);
    }
}
