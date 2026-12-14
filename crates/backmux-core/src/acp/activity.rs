//! Shared patch rules for activity reported in ACP session updates.
use serde_json::Value;

/// Each top-level metadata value is atomic. Null removes that key.
pub(crate) fn patch_meta(current: &mut Value, patch: &Value) {
    let Some(fields) = patch.as_object() else {
        if patch.is_null() {
            *current = Value::Null;
        }
        return;
    };
    if !current.is_object() {
        *current = Value::Object(Default::default());
    }
    let map = current.as_object_mut().unwrap();
    for (key, value) in fields {
        if value.is_null() {
            map.remove(key);
        } else {
            map.insert(key.clone(), value.clone());
        }
    }
}

use super::policy::ToolKind;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

/// The reporting session scopes each ID. A subagent ID names the child,
/// while the reporting session is its parent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Subagent,
    Terminal,
    ToolCall,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Activity {
    pub kind: Kind,
    pub session_id: String,
    pub id: String,
    pub title: Option<String>,
    pub state: Option<String>,
    pub cancel: bool,
    pub tool_kind: Option<String>,
}

impl Activity {
    pub fn cancel_message(&self) -> Option<(&'static str, Value)> {
        if !self.cancel {
            return None;
        }
        Some(match self.kind {
            Kind::Subagent => ("session/cancel", json!({"sessionId":self.id})),
            Kind::Terminal => (
                "terminal/cancel",
                json!({"sessionId":self.session_id,"terminalId":self.id}),
            ),
            Kind::ToolCall => (
                "tool_call/cancel",
                json!({"sessionId":self.session_id,"toolCallId":self.id}),
            ),
        })
    }

    fn patch(&mut self, update: &Value) {
        if let Some(caps) = update.get("capabilities") {
            self.cancel = caps["cancel"].is_object();
        }
        let title_key = if self.kind == Kind::Terminal {
            "command"
        } else {
            "title"
        };
        if let Some(title) = update.get(title_key) {
            self.title = title.as_str().map(str::to_owned);
        }
        if let Some(kind) = update.get("kind") {
            self.tool_kind = kind.as_str().map(str::to_owned);
        }
        let state = match self.kind {
            Kind::ToolCall => update.get("status"),
            Kind::Subagent => update.get("state").map(|v| v.get("state").unwrap_or(v)),
            Kind::Terminal => None,
        };
        if let Some(s) = state {
            self.state = s.as_str().map(str::to_owned);
        }
    }
}

/// Keep only control metadata, never terminal output or tool arguments.
/// The broker checks each cancellation again after a client selects it.
#[derive(Debug, Default)]
pub(crate) struct Activities {
    active: BTreeMap<(Kind, String, String), Activity>,
}

impl Activities {
    pub fn iter(&self) -> impl Iterator<Item = &Activity> {
        self.active.values()
    }

    pub fn restore(&mut self, entries: &Value) {
        if let Some(items) = entries.as_array() {
            self.active.clear();
            for item in items {
                if let Ok(a) = serde_json::from_value::<Activity>(item.clone()) {
                    self.active
                        .insert((a.kind, a.session_id.clone(), a.id.clone()), a);
                }
            }
        }
    }

    pub fn child(&self, id: &str) -> Option<&Activity> {
        self.iter().find(|a| a.kind == Kind::Subagent && a.id == id)
    }

    pub fn get(&self, kind: Kind, session: &str, id: &str) -> Option<&Activity> {
        self.active.get(&(kind, session.into(), id.into()))
    }

    pub fn observe(&mut self, sid: &str, update: &Value) {
        let (kind, id) = match update["sessionUpdate"].as_str() {
            Some("tool_call" | "tool_call_update") => (Kind::ToolCall, &update["toolCallId"]),
            Some("terminal_update") => (Kind::Terminal, &update["terminalId"]),
            Some("subagent_update") => (Kind::Subagent, &update["sessionId"]),
            Some("state_update") => {
                if let Some(child) = self
                    .active
                    .values_mut()
                    .find(|a| a.kind == Kind::Subagent && a.id == sid)
                {
                    child.patch(update);
                }
                return;
            }
            _ => return,
        };
        let Some(id) = id.as_str() else {
            return;
        };
        let key = (kind, sid.to_owned(), id.to_owned());
        if (kind == Kind::Terminal && update["exitStatus"].is_object())
            || (kind == Kind::ToolCall
                && matches!(
                    update["status"].as_str(),
                    Some("completed" | "cancelled" | "failed")
                ))
        {
            self.active.remove(&key);
            return;
        }
        if kind == Kind::Subagent
            && (id == sid || self.child(id).is_some_and(|a| a.session_id != sid))
        {
            return;
        }
        let active = self.active.entry(key).or_insert_with(|| Activity {
            kind,
            session_id: sid.into(),
            id: id.into(),
            title: None,
            state: None,
            cancel: false,
            tool_kind: None,
        });
        active.patch(update);
    }

    pub fn permission_kind(&self, params: &Value) -> ToolKind {
        let call = permission_call(params);
        let kind = match call.get("kind") {
            Some(k) => k.as_str(),
            None => self
                .get(
                    Kind::ToolCall,
                    params["sessionId"].as_str().unwrap_or(""),
                    call["toolCallId"].as_str().unwrap_or(""),
                )
                .and_then(|a| a.tool_kind.as_deref()),
        };
        ToolKind::from_acp(kind)
    }

    pub fn allowed(&self, root: &str, method: &str, params: &Value) -> bool {
        let sid = params["sessionId"].as_str().unwrap_or(root);
        let (kind, id) = match method {
            "session/cancel" if sid != root => return self.child(sid).is_some_and(|c| c.cancel),
            "session/close" | "session/prompt" if sid != root => return false,
            "terminal/cancel" => (Kind::Terminal, &params["terminalId"]),
            "tool_call/cancel" => (Kind::ToolCall, &params["toolCallId"]),
            _ => return true,
        };
        id.as_str()
            .and_then(|id| self.get(kind, sid, id))
            .is_some_and(|a| a.cancel)
    }
}

/// Interpret both permission shapes without rewriting the forwarded request.
/// A command subject is an execution request even without a linked tool.
pub(crate) fn permission_call(params: &Value) -> Value {
    let subject = &params["subject"];
    match subject["type"].as_str() {
        Some("tool_call") => subject["toolCall"].clone(),
        Some("command") => json!({
            "toolCallId":subject["toolCallId"],"kind":"execute",
            "title":subject["command"],"rawInput":{"command":subject["command"],"cwd":subject["cwd"]}
        }),
        None if subject.is_null() => params["toolCall"].clone(),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_and_partial_tool_subjects_keep_their_effective_kind() {
        let mut a = Activities::default();
        let req =
            json!({"sessionId":"s", "subject":{"type":"tool_call","toolCall":{"toolCallId":"x"}}});
        let cmd = json!({"subject":{"type":"command","command":"make","cwd":"/tmp"}});
        a.observe(
            "s",
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"x","kind":"edit"}),
        );
        a.observe(
            "child",
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"x","kind":"read"}),
        );
        assert_eq!(a.permission_kind(&req), ToolKind::Edit);
        assert_eq!(a.permission_kind(&cmd), ToolKind::Execute);
        a.observe(
            "s",
            &json!({"sessionUpdate":"tool_call_update","toolCallId":"x","kind":null}),
        );
        assert_eq!(a.permission_kind(&req), ToolKind::Other);
    }
}
