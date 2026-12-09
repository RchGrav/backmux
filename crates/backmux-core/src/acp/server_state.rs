//! State machine for the durable ACP broker server.
//!
//! Manages 1 controller + N read-only observers, strict observer allow-listing,
//! per-client request ID remapping in both directions, pending `a2c` request
//! preservation across disconnects/handovers, bounded per-client queues,
//! streaming replay, and clean agent-exit draining.

use std::collections::HashMap;
use std::sync::mpsc::Sender;

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::event_log::{EventDir, EventLog};
use crate::acp::protocol::{
    JsonRpcId, JsonRpcResponse, ERR_READ_ONLY_OBSERVER, ERR_SESSION_ALREADY_ACTIVE,
    ERR_UNSUPPORTED_PROTOCOL_VERSION,
};
use crate::acp::server_client::{ClientHandle, ClientRole, ClientWriter};
pub use crate::acp::server_client::ClientId;
use crate::acp::server_perms::PendingA2cQueue;
use crate::acp::server_replay::{
    attach_backmux_meta, broker_event_notification, extract_backmux_role, extract_replay_from,
    is_observer_allowed_method, replay_complete_notifications, replay_notification_for,
    set_result_backmux_meta,
};

/// Central single-threaded coordinator state for an ACP broker instance.
pub struct BrokerState {
    agent_tx: Sender<String>,
    event_log: EventLog,
    cached_init_result: Value,
    protocol_version: u32,
    session_id: String,
    session_result: Value,
    replay_epoch_floor: u64,
    clients: HashMap<ClientId, ClientHandle>,
    controller_id: Option<ClientId>,
    ever_joined: bool,
    next_agent_req_id: i64,
    next_broker_req_id: i64,
    in_flight_c2a: HashMap<i64, (ClientId, JsonRpcId)>,
    pending_a2c: PendingA2cQueue,
}

impl BrokerState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        agent_tx: Sender<String>,
        event_log: EventLog,
        cached_init_result: Value,
        protocol_version: u32,
        session_id: String,
        session_result: Value,
        replay_epoch_floor: u64,
        initial_agent_req_id: i64,
    ) -> Self {
        Self {
            agent_tx,
            event_log,
            cached_init_result,
            protocol_version,
            session_id,
            session_result,
            replay_epoch_floor,
            clients: HashMap::new(),
            controller_id: None,
            ever_joined: false,
            next_agent_req_id: initial_agent_req_id,
            next_broker_req_id: 1,
            in_flight_c2a: HashMap::new(),
            pending_a2c: PendingA2cQueue::default(),
        }
    }

    pub fn handle_client_connected(&mut self, client_id: ClientId, writer: ClientWriter) {
        let role = if self.controller_id.is_none() {
            self.controller_id = Some(client_id);
            ClientRole::Controller
        } else {
            ClientRole::Observer
        };
        self.clients.insert(client_id, ClientHandle { writer, role, joined: false });
    }

    pub fn handle_client_disconnected(&mut self, client_id: ClientId) {
        if let Some(handle) = self.clients.remove(&client_id) {
            handle.writer.abort();
        }
        self.pending_a2c.clear_client(client_id);
        if self.controller_id == Some(client_id) {
            self.controller_id = None;
            self.record_and_broadcast_broker_event(json!({
                "type": "controller_changed",
                "controller": Value::Null,
                "previous": client_id
            }));
        }
    }

    /// Handles clean agent exit: logs `agent_exited`, fails every open `c2a`
    /// client request with `-32603`, and flushes + joins all client writers.
    pub fn handle_agent_exited(&mut self, code: Option<i32>, signal: Option<i32>) {
        let exit_data = json!({"code": code, "signal": signal});
        self.record_and_broadcast_broker_event(json!({
            "type": "agent_exited", "code": code, "signal": signal
        }));
        let open: Vec<(ClientId, JsonRpcId)> = self.in_flight_c2a.drain().map(|(_, v)| v).collect();
        for (client_id, orig_id) in open {
            let err_resp = JsonRpcResponse::err_with_data(orig_id, -32603, "agent exited", exit_data.clone());
            self.send_json_to(client_id, &err_resp);
        }
        self.flush_and_join_clients();
    }

    pub fn flush_and_join_clients(&mut self) {
        for (_, handle) in self.clients.drain() {
            handle.writer.flush_and_join();
        }
    }

    pub fn handle_client_line(&mut self, client_id: ClientId, line: &str) -> Result<(), AcpError> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let val: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                self.send_json_to(client_id, &JsonRpcResponse::err(JsonRpcId::Null, -32700, format!("parse error: {e}")));
                return Ok(());
            }
        };
        if val.get("method").is_none() && val.get("id").is_some() {
            return self.handle_client_response(client_id, val);
        }
        let Some(method) = val.get("method").and_then(Value::as_str).map(str::to_string) else {
            self.send_json_to(client_id, &JsonRpcResponse::err(JsonRpcId::Null, -32600, "invalid JSON-RPC message"));
            return Ok(());
        };
        let id = val.get("id").and_then(|v| serde_json::from_value::<JsonRpcId>(v.clone()).ok());
        let params = val.get("params").cloned();
        match method.as_str() {
            "initialize" => self.handle_initialize(client_id, id, params),
            "_backmux/take_control" => self.handle_take_control(client_id, id),
            "session/resume" | "session/load" => self.handle_session_join(client_id, id, params),
            "session/new" => self.handle_session_new(client_id, id, params),
            _ => self.handle_client_forward(client_id, &method, id, val),
        }
    }

    pub fn handle_agent_line(&mut self, line: &str) -> Result<(), AcpError> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            return Ok(());
        };
        let rec = self.event_log.append(EventDir::A2c, val)?;
        let msg = rec.msg;

        let has_method = msg.get("method").is_some();
        let has_id = msg.get("id").is_some();

        if has_method && !has_id {
            let mut notif = msg;
            if notif.get("method").and_then(Value::as_str) == Some("session/update") {
                attach_backmux_meta(&mut notif, json!({"seq": rec.seq, "ts_ms": rec.ts_ms}));
            }
            self.broadcast_to_joined(&notif);
            return Ok(());
        }
        if has_method && has_id {
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("").to_string();
            let Ok(agent_id) = serde_json::from_value::<JsonRpcId>(msg["id"].clone()) else {
                return Ok(());
            };
            self.pending_a2c.push(agent_id, method, msg.get("params").cloned().unwrap_or(Value::Null));
            if let Some(cid) = self.joined_controller_id() {
                self.deliver_pending_a2c(cid);
            }
            return Ok(());
        }
        if let Some(agent_num) = msg.get("id").and_then(Value::as_i64) {
            if let Some((client_id, orig_id)) = self.in_flight_c2a.remove(&agent_num) {
                let mut resp = msg;
                resp["id"] = serde_json::to_value(orig_id).unwrap_or(Value::Null);
                self.send_json_to(client_id, &resp);
            }
        }
        Ok(())
    }

    fn handle_initialize(&mut self, client_id: ClientId, id: Option<JsonRpcId>, params: Option<Value>) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        if let Some(req_ver) = params.as_ref().and_then(|p| p.get("protocolVersion")).and_then(Value::as_u64) {
            if req_ver as u32 != self.protocol_version {
                let resp = JsonRpcResponse::err_with_data(
                    req_id, ERR_UNSUPPORTED_PROTOCOL_VERSION, "unsupported protocolVersion",
                    json!({"requested": req_ver, "supported": self.protocol_version}),
                );
                self.send_json_to(client_id, &resp);
                return Ok(());
            }
        }
        if let Some(role_req) = extract_backmux_role(params.as_ref()) {
            self.apply_requested_role(client_id, role_req);
        }
        let mut result = self.cached_init_result.clone();
        set_result_backmux_meta(
            &mut result,
            json!({"role": self.client_role(client_id).as_str(), "sessionId": self.session_id, "clientId": client_id}),
        );
        self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, result));
        Ok(())
    }

    fn handle_take_control(&mut self, client_id: ClientId, id: Option<JsonRpcId>) -> Result<(), AcpError> {
        let prev = self.promote_to_controller(client_id);
        if let Some(req_id) = id {
            let resp = JsonRpcResponse::ok(
                req_id, json!({"role": "controller", "previousController": prev, "sessionId": self.session_id}),
            );
            self.send_json_to(client_id, &resp);
        }
        if self.clients.get(&client_id).is_some_and(|c| c.joined) {
            self.deliver_pending_a2c(client_id);
        }
        Ok(())
    }

    fn handle_session_join(&mut self, client_id: ClientId, id: Option<JsonRpcId>, params: Option<Value>) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        if let Some(req_sid) = params.as_ref().and_then(|p| p.get("sessionId")).and_then(Value::as_str) {
            if req_sid != self.session_id {
                let resp = JsonRpcResponse::err_with_data(
                    req_id, -32602, "sessionId does not match live broker session", json!({"sessionId": self.session_id}),
                );
                self.send_json_to(client_id, &resp);
                return Ok(());
            }
        }
        if let Some(role_req) = extract_backmux_role(params.as_ref()) {
            self.apply_requested_role(client_id, role_req);
        }
        let effective_from = extract_replay_from(params.as_ref()).max(self.replay_epoch_floor);
        if !self.replay_to_client(client_id, effective_from)? {
            return Ok(());
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.joined = true;
        }
        self.ever_joined = true;
        let mut result = self.session_result.clone();
        if let Some(obj) = result.as_object_mut() {
            obj.insert("sessionId".to_string(), json!(self.session_id));
        } else {
            result = json!({"sessionId": self.session_id});
        }
        set_result_backmux_meta(
            &mut result, json!({"role": self.client_role(client_id).as_str(), "sessionId": self.session_id}),
        );
        self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, result));
        if self.is_controller(client_id) {
            self.deliver_pending_a2c(client_id);
        }
        Ok(())
    }

    fn handle_session_new(&mut self, client_id: ClientId, id: Option<JsonRpcId>, params: Option<Value>) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        if self.ever_joined || !self.is_controller(client_id) {
            let resp = JsonRpcResponse::err_with_data(
                req_id, ERR_SESSION_ALREADY_ACTIVE, "session already active", json!({"sessionId": self.session_id}),
            );
            self.send_json_to(client_id, &resp);
            return Ok(());
        }
        self.handle_session_join(client_id, Some(req_id), params)
    }

    fn handle_client_forward(&mut self, client_id: ClientId, method: &str, id: Option<JsonRpcId>, mut val: Value) -> Result<(), AcpError> {
        if !self.is_controller(client_id) && !is_observer_allowed_method(method) {
            let resp = JsonRpcResponse::err(id.unwrap_or(JsonRpcId::Null), ERR_READ_ONLY_OBSERVER, "read-only observer");
            self.send_json_to(client_id, &resp);
            return Ok(());
        }

        if let Some(orig_id) = id {
            let agent_id = self.alloc_agent_req_id();
            self.in_flight_c2a.insert(agent_id, (client_id, orig_id));
            val["id"] = json!(agent_id);
        }
        self.event_log.append(EventDir::C2a, val.clone())?;
        self.write_agent_json(&val)?;

        // Per ACP, cancelling a turn resolves pending permission requests as cancelled.
        if method == "session/cancel" {
            for perm in self.pending_a2c.drain_permissions() {
                let outcome = json!({"outcome": "cancelled"});
                let resp = JsonRpcResponse::ok(perm.agent_id, json!({"outcome": outcome}));
                let resp_val = serde_json::to_value(&resp).map_err(|e| AcpError::Json(e.to_string()))?;
                self.event_log.append(EventDir::C2a, resp_val)?;
                self.write_agent_json(&resp)?;
                self.record_and_broadcast_broker_event(json!({
                    "type": "permission_answered",
                    "sessionId": self.session_id,
                    "toolCall": perm.params.get("toolCall").cloned().unwrap_or(Value::Null),
                    "outcome": outcome,
                    "answeredBy": client_id
                }));
            }
        }
        Ok(())
    }

    fn handle_client_response(
        &mut self,
        client_id: ClientId,
        mut val: Value,
    ) -> Result<(), AcpError> {
        let Ok(resp_id) = serde_json::from_value::<JsonRpcId>(val["id"].clone()) else {
            return Ok(());
        };
        if !self.is_controller(client_id) {
            let resp = JsonRpcResponse::err(resp_id, ERR_READ_ONLY_OBSERVER, "read-only observer");
            self.send_json_to(client_id, &resp);
            return Ok(());
        }

        if let Some(req) = self.pending_a2c.take_matching(client_id, &resp_id) {
            val["id"] = serde_json::to_value(&req.agent_id).unwrap_or(Value::Null);
            self.event_log.append(EventDir::C2a, val.clone())?;
            self.write_agent_json(&val)?;

            if req.method == "session/request_permission" {
                let outcome = val
                    .get("result")
                    .and_then(|r| r.get("outcome").cloned().or_else(|| Some(r.clone())))
                    .or_else(|| val.get("error").cloned())
                    .unwrap_or(Value::Null);
                self.record_and_broadcast_broker_event(json!({
                    "type": "permission_answered",
                    "sessionId": self.session_id,
                    "toolCall": req.params.get("toolCall").cloned().unwrap_or(Value::Null),
                    "outcome": outcome,
                    "answeredBy": client_id
                }));
            }
        }
        Ok(())
    }

    fn replay_to_client(&mut self, client_id: ClientId, replay_from: u64) -> Result<bool, AcpError> {
        let log_path = self.event_log.path().to_path_buf();
        let session_id = self.session_id.clone();
        let mut overflowed = false;
        EventLog::stream_from(&log_path, replay_from, |rec| {
            let Some(notif) = replay_notification_for(&rec, &session_id) else {
                return true;
            };
            let Ok(line) = serde_json::to_string(&notif) else {
                return true;
            };
            match self.clients.get(&client_id) {
                Some(c) if c.writer.try_push(line) => true,
                Some(_) => {
                    overflowed = true;
                    false
                }
                None => false,
            }
        })?;
        if overflowed {
            self.disconnect_overflowed_client(client_id);
            return Ok(false);
        }
        for notif in replay_complete_notifications(&self.session_id, self.event_log.last_seq(), self.protocol_version) {
            if !self.send_json_to(client_id, &notif) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn deliver_pending_a2c(&mut self, controller_id: ClientId) {
        for req in self.pending_a2c.prepare_for_controller(controller_id, &mut self.next_broker_req_id) {
            if !self.send_json_to(controller_id, &req) {
                break;
            }
        }
    }

    fn apply_requested_role(&mut self, client_id: ClientId, role_req: &str) {
        if role_req == "controller" {
            self.promote_to_controller(client_id);
        } else if role_req == "observer" && self.controller_id == Some(client_id) {
            self.controller_id = None;
            if let Some(c) = self.clients.get_mut(&client_id) {
                c.role = ClientRole::Observer;
            }
        }
    }

    fn promote_to_controller(&mut self, client_id: ClientId) -> Option<ClientId> {
        let prev = self.controller_id;
        if prev == Some(client_id) {
            return prev;
        }
        if let Some(old_id) = prev {
            if let Some(c) = self.clients.get_mut(&old_id) {
                c.role = ClientRole::Observer;
            }
            self.pending_a2c.clear_client(old_id);
        }
        self.controller_id = Some(client_id);
        if let Some(c) = self.clients.get_mut(&client_id) {
            c.role = ClientRole::Controller;
        }
        self.record_and_broadcast_broker_event(json!({
            "type": "controller_changed", "controller": client_id, "previous": prev
        }));
        prev
    }

    fn record_and_broadcast_broker_event(&mut self, event: Value) {
        if let Ok(rec) = self.event_log.append(EventDir::Broker, event) {
            self.broadcast_to_joined(&broker_event_notification(&rec, &self.session_id, false));
        }
    }

    fn disconnect_overflowed_client(&mut self, client_id: ClientId) {
        if let Some(handle) = self.clients.remove(&client_id) {
            handle.writer.abort();
        }
        self.pending_a2c.clear_client(client_id);
        if self.controller_id == Some(client_id) {
            self.controller_id = None;
        }
        self.record_and_broadcast_broker_event(json!({"type": "client_overflow", "clientId": client_id}));
    }

    fn is_controller(&self, client_id: ClientId) -> bool {
        self.controller_id == Some(client_id)
    }

    fn joined_controller_id(&self) -> Option<ClientId> {
        self.controller_id.filter(|cid| self.clients.get(cid).is_some_and(|c| c.joined))
    }

    fn client_role(&self, client_id: ClientId) -> ClientRole {
        self.clients.get(&client_id).map(|c| c.role).unwrap_or(ClientRole::Observer)
    }

    fn alloc_agent_req_id(&mut self) -> i64 {
        let id = self.next_agent_req_id;
        self.next_agent_req_id += 1;
        id
    }

    fn send_json_to<T: serde::Serialize>(&mut self, client_id: ClientId, msg: &T) -> bool {
        let Ok(line) = serde_json::to_string(msg) else {
            return true;
        };
        let pushed = self.clients.get(&client_id).is_some_and(|c| c.writer.try_push(line));
        if !pushed && self.clients.contains_key(&client_id) {
            self.disconnect_overflowed_client(client_id);
            return false;
        }
        pushed
    }

    fn broadcast_to_joined(&mut self, msg: &Value) {
        let Ok(line) = serde_json::to_string(msg) else {
            return;
        };
        let overflowed: Vec<ClientId> = self
            .clients
            .iter()
            .filter(|(_, c)| c.joined && !c.writer.try_push(line.clone()))
            .map(|(&cid, _)| cid)
            .collect();
        for cid in overflowed {
            self.disconnect_overflowed_client(cid);
        }
    }

    fn write_agent_json<T: serde::Serialize>(&mut self, msg: &T) -> Result<(), AcpError> {
        let line = serde_json::to_string(msg).map_err(|e| AcpError::Json(e.to_string()))?;
        self.agent_tx.send(line).map_err(|_| AcpError::Closed)
    }
}
