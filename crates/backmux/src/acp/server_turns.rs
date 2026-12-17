//! Prompts, turn state, and client names for the ACP broker.
//!
//! A controller's `session/prompt` is shown to the other joined clients as
//! `user_message_chunk` updates; the sender already shows it. A turn is the
//! time while at least one forwarded prompt has no response from the agent:
//! the broker records `turn_started` when the first prompt is forwarded and
//! `turn_ended` on final v1 reply or a v2 idle transition. A client that joins during a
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
    let raw = params?
        .get("_meta")?
        .get("backmux")?
        .get("client")?
        .get("name")?
        .as_str()?;
    let name: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(CLIENT_NAME_MAX)
        .collect();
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
        if !self.standard_v2() {
            self.show_prompt_to_others(sender, rec);
        }
        if let Some(id) = agent_id {
            self.running_prompts.insert(id);
            self.start_turn();
        }
    }

    // A v2 agent sends the inserted message itself. Earlier adapters use
    // v1 capabilities and rely on the broker to supply the user message.
    pub(crate) fn standard_v2(&self) -> bool {
        self.protocol_version == 2 && self.cached_init_result["info"].is_object()
    }

    fn show_prompt_to_others(&mut self, sender: Option<ClientId>, rec: &EventRecord) {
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
                let Some(pushed) = self
                    .clients
                    .get(&cid)
                    .map(|c| c.writer.try_push(line.clone()))
                else {
                    continue 'clients;
                };
                if let Err(e) = pushed {
                    self.drop_client(cid, e);
                    continue 'clients;
                }
            }
        }
    }

    fn start_turn(&mut self) {
        if self.turn_record.is_none() {
            self.turn_record =
                self.record_and_broadcast_broker_event(json!({"type": "turn_started"}));
        }
    }

    pub(crate) fn turn_active(&self) -> bool {
        !self.running_prompts.is_empty() || self.turn_record.is_some() || self.foreground.busy()
    }

    /// A v2 agent may start work without a prompt. The session snapshot
    /// covers all foreground work, including a request for user action.
    pub(crate) fn observe_foreground(&mut self, params: &Value) {
        use super::lifecycle::Transition;
        if self.protocol_version != 2 || params["update"]["sessionUpdate"] != "state_update" {
            return;
        }
        if params["sessionId"] != self.session_id {
            if self.pending_new_session.is_some() {
                self.pending_state = Some(params.clone());
            }
            return;
        }
        let update = &params["update"];
        match self.foreground.apply(update) {
            Transition::Started => self.start_turn(),
            Transition::Ended => {
                let mut event = json!({"type": "turn_ended", "stopReason": update["stopReason"]});
                if update["stopReason"] == "error" {
                    event["error"] = json!(super::error::rpc_message(&update["error"]));
                    event["code"] = update["error"]["code"].clone();
                }
                self.end_turn(event);
                self.try_start_next_drain();
            }
            Transition::Unchanged => {}
        }
    }

    /// Acknowledging insertion releases a request ID, not the session.
    pub(crate) fn prompt_answered(&mut self, agent_id: i64, msg: &Value) -> bool {
        if !self.running_prompts.remove(&agent_id) || !self.running_prompts.is_empty() {
            return false;
        }
        if self.protocol_version == 2
            && (msg["result"]["messageId"].is_string() || self.foreground.busy())
        {
            return !self.turn_active();
        }
        if self.turn_record.is_none() {
            return true;
        }
        let mut event = json!({"type": "turn_ended", "stopReason": msg["result"]["stopReason"]});
        if let Some(err) = msg.get("error") {
            event["error"] = json!(super::error::rpc_message(err));
            if let Some(code) = err["code"].as_i64() {
                event["code"] = json!(code);
            }
        }
        self.end_turn(event);
        true
    }

    pub(crate) fn end_turn_on_exit(&mut self) {
        if self.turn_active() {
            self.running_prompts.clear();
            self.foreground = Default::default();
            self.end_turn(
                json!({"type": "turn_ended", "stopReason": Value::Null, "error": "agent exited"}),
            );
        }
    }

    fn end_turn(&mut self, mut event: Value) {
        if let Some(gateway) = &self.gateway {
            event["gateway"] = json!(gateway.snapshot());
        }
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
    pub(crate) fn send_json_to<T: serde::Serialize>(
        &mut self,
        client_id: ClientId,
        msg: &T,
    ) -> bool {
        let Ok(line) = serde_json::to_string(msg) else {
            return true;
        };
        let Some(pushed) = self
            .clients
            .get(&client_id)
            .map(|c| c.writer.try_push(line))
        else {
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

    pub(crate) fn write_agent_json<T: serde::Serialize>(
        &mut self,
        msg: &T,
    ) -> Result<(), AcpError> {
        self.send_agent_raw(msg).map(|_| ())
    }
}
