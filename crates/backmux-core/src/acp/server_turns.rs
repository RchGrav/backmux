//! Prompts, turn state, and client names for the ACP broker.
//!
//! A controller's `session/prompt` is shown to the other joined clients as
//! `user_message_chunk` updates; the sender already shows it. A turn is the
//! time while at least one forwarded prompt has no response from the agent:
//! the broker records `turn_started` when the first prompt is forwarded and
//! `turn_ended` when the last response arrives. A client that joins during a
//! turn receives `turn_started` after the replay.

use serde_json::{json, Value};

use crate::acp::agent_writer::AgentWriteReq;
use crate::acp::client::AcpError;
use crate::acp::event_log::EventRecord;
use crate::acp::server_client::{ClientId, PushError};
use crate::acp::server_replay::{broker_event_notification, prompt_chunk_notifications};
use crate::acp::server_state::BrokerState;

/// Longest client name kept, in characters (as the `chat-name` setting).
const CLIENT_NAME_MAX: usize = 64;

/// The name in `initialize`'s `_meta.backmux.client.name`, without control
/// characters and at most `CLIENT_NAME_MAX` characters; `None` when absent
/// or empty.
pub(crate) fn extract_client_name(params: Option<&Value>) -> Option<String> {
    let raw = params?.get("_meta")?.get("backmux")?.get("client")?.get("name")?.as_str()?;
    let name: String = raw.chars().filter(|c| !c.is_control()).take(CLIENT_NAME_MAX).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

impl BrokerState {
    /// The client's name, or `editor <id>` when it gave none.
    pub(crate) fn client_name(&self, client_id: ClientId) -> String {
        self.clients
            .get(&client_id)
            .and_then(|c| c.name.clone())
            .unwrap_or_else(|| format!("editor {client_id}"))
    }

    /// The client's name as an event field, or null for no client.
    pub(crate) fn client_name_value(&self, client_id: Option<ClientId>) -> Value {
        client_id.map_or(Value::Null, |id| json!(self.client_name(id)))
    }

    /// A `session/prompt` from `sender` (`None` when broker-originated via
    /// `_backmux/msg` or the durable queue) was logged as `rec` and forwarded
    /// to the agent with request ID `agent_id`.
    pub(crate) fn prompt_forwarded(
        &mut self,
        sender: Option<ClientId>,
        rec: &EventRecord,
        agent_id: Option<i64>,
    ) {
        let lines: Vec<String> = prompt_chunk_notifications(rec, &self.session_id, false)
            .iter()
            .filter_map(|n| serde_json::to_string(n).ok())
            .collect();
        let others: Vec<ClientId> = self
            .clients
            .iter()
            .filter(|(&id, c)| c.joined && Some(id) != sender)
            .map(|(&id, _)| id)
            .collect();
        'clients: for cid in others {
            for line in &lines {
                let Some(pushed) = self.clients.get(&cid).map(|c| c.writer.try_push(line.clone())) else {
                    continue 'clients;
                };
                if let Err(e) = pushed {
                    self.drop_client(cid, e);
                    continue 'clients;
                }
            }
        }
        let Some(agent_id) = agent_id else {
            return;
        };
        let first = self.running_prompts.is_empty();
        self.running_prompts.insert(agent_id);
        if first {
            self.turn_record = self.record_and_broadcast_broker_event(json!({"type": "turn_started"}));
        }
    }

    /// The agent answered request `agent_id`. When it was the last running
    /// prompt, records `turn_ended` with the stop reason or the error and
    /// returns `true`.
    pub(crate) fn prompt_answered(&mut self, agent_id: i64, msg: &Value) -> bool {
        if !self.running_prompts.remove(&agent_id) || !self.running_prompts.is_empty() {
            return false;
        }
        let stop = msg.get("result").and_then(|r| r.get("stopReason")).cloned().unwrap_or(Value::Null);
        let mut event = json!({"type": "turn_ended", "stopReason": stop});
        if let Some(err) = msg.get("error") {
            event["error"] = err.get("message").cloned().unwrap_or_else(|| json!("error"));
        }
        self.end_turn(event);
        true
    }

    /// The agent exited during a turn: the turn ends with no stop reason.
    pub(crate) fn end_turn_on_exit(&mut self) {
        if !self.running_prompts.is_empty() {
            self.running_prompts.clear();
            self.end_turn(json!({"type": "turn_ended", "stopReason": Value::Null, "error": "agent exited"}));
        }
    }

    fn end_turn(&mut self, event: Value) {
        self.turn_record = None;
        self.record_and_broadcast_broker_event(event);
    }

    /// Sends a joining client the current turn state: `turn_started` when a
    /// turn is running. Returns false if the client was dropped.
    pub(crate) fn send_turn_state(&mut self, client_id: ClientId) -> bool {
        let Some(rec) = self.turn_record.clone() else {
            return true;
        };
        let notif = broker_event_notification(&rec, &self.session_id, true);
        self.send_json_to(client_id, &notif)
    }

    /// Queues `msg` for one client. Returns false if the client is gone or
    /// was dropped because the push failed.
    pub(crate) fn send_json_to<T: serde::Serialize>(&mut self, client_id: ClientId, msg: &T) -> bool {
        let Ok(line) = serde_json::to_string(msg) else {
            return true;
        };
        let Some(pushed) = self.clients.get(&client_id).map(|c| c.writer.try_push(line)) else {
            return false;
        };
        match pushed {
            Ok(()) => true,
            Err(e) => {
                self.drop_client(client_id, e);
                false
            }
        }
    }

    pub(crate) fn broadcast_to_joined(&mut self, msg: &Value) {
        let Ok(line) = serde_json::to_string(msg) else {
            return;
        };
        let failed: Vec<(ClientId, PushError)> = self
            .clients
            .iter()
            .filter(|(_, c)| c.joined)
            .filter_map(|(&cid, c)| c.writer.try_push(line.clone()).err().map(|e| (cid, e)))
            .collect();
        for (cid, e) in failed {
            self.drop_client(cid, e);
        }
    }

    pub(crate) fn send_agent_raw<T: serde::Serialize>(&mut self, msg: &T) -> Result<u64, AcpError> {
        let line = serde_json::to_string(msg).map_err(|e| AcpError::Json(e.to_string()))?;
        let write_id = self.next_write_id;
        self.next_write_id += 1;
        self.agent_tx.try_send(AgentWriteReq { write_id, line })?;
        Ok(write_id)
    }

    pub(crate) fn write_agent_json<T: serde::Serialize>(&mut self, msg: &T) -> Result<(), AcpError> {
        self.send_agent_raw(msg).map(|_| ())
    }
}
