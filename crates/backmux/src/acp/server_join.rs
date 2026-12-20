//! Client handshake and control for the ACP broker: `initialize`,
//! `session/resume` / `session/load` (join with replay), `session/new`, and
//! `_backmux/take_control`.

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::protocol::{
    JsonRpcId, JsonRpcResponse, SessionNewParams, ERR_READ_ONLY_OBSERVER,
    ERR_SESSION_ALREADY_ACTIVE, ERR_UNSUPPORTED_PROTOCOL_VERSION,
};
use crate::acp::server_client::{ClientId, ClientRole, ReplayJob};
use crate::acp::server_replay::{
    extract_backmux_role, extract_replay_from, replay_complete_notifications,
    set_result_backmux_meta,
};
use crate::acp::server_state::BrokerState;
use crate::acp::server_turns::extract_client_name;

impl BrokerState {
    pub(crate) fn handle_initialize(&mut self, client_id: ClientId, id: Option<JsonRpcId>, params: Option<Value>) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        if let Some(req_ver) = params.as_ref().and_then(|p| p.get("protocolVersion")).and_then(Value::as_u64) {
            if req_ver < u64::from(self.protocol_version) {
                let resp = JsonRpcResponse::err_with_data(
                    req_id, ERR_UNSUPPORTED_PROTOCOL_VERSION, "unsupported protocolVersion",
                    json!({"requested": req_ver, "supported": [self.protocol_version]}),
                );
                self.send_json_to(client_id, &resp);
                return Ok(());
            }
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.standard_resume = self.protocol_version == 2
                && params.as_ref().is_some_and(|p| p["info"].is_object());
        }
        if let Some(name) = extract_client_name(params.as_ref()) {
            if let Some(c) = self.clients.get_mut(&client_id) {
                c.name = Some(name);
            }
        }
        if let Some(role_req) = extract_backmux_role(params.as_ref()) {
            self.apply_requested_role(client_id, role_req);
        }
        if !self.owner_claimed
            && params
                .as_ref()
                .and_then(|p| p.pointer("/_meta/backmux/owner"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            self.owner_client_id = Some(client_id);
            self.owner_claimed = true;
        }
        let mut result = self.cached_init_result.clone();
        // Joining clients cannot replace the system prompt chosen at broker launch.
        for path in ["/agentCapabilities/sessionCapabilities", "/capabilities/session"] {
            if let Some(caps) = result.pointer_mut(path).and_then(Value::as_object_mut) {
                caps.remove("systemPrompt");
            }
        }
        let meta = json!({
            "role": self.client_role(client_id).as_str(),
            "sessionId": self.session_id,
            "segment": self.event_log.segment(),
            "activities": self.activities.iter().collect::<Vec<_>>(),
            "clientId": client_id,
            "controllerId": self.controller_id,
            "gateway": self.gateway.as_ref().map(|g| g.snapshot()),
            "activeTurns": self.running_prompts.len().max(usize::from(self.turn_active())),
            "mcpConfigured": self.has_backmux_mcp,
            "mcp": self.mcp.status(Some(self.has_backmux_mcp)),
            "builtinSystem": matches!(&self.policy, crate::acp::policy::BrokerPolicy::Named(p) if p.builtin_system),
            "policyMode": self.policy.mode_str(),
            "policyName": self.policy.policy_name(),
        });
        set_result_backmux_meta(&mut result, meta);
        self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, result));
        Ok(())
    }

    pub(crate) fn handle_take_control(&mut self, client_id: ClientId, id: Option<JsonRpcId>) -> Result<(), AcpError> {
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

    /// Joins a client to the session. The replay of the live log segment is
    /// queued first; the client's writer thread streams it from the file.
    /// Messages broadcast after this point have a higher `seq` than the
    /// replay's last record and are written after the replay.
    pub(crate) fn handle_session_join(&mut self, client_id: ClientId, id: Option<JsonRpcId>, params: Option<Value>) -> Result<(), AcpError> {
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
        if !self.owner_claimed
            && params
                .as_ref()
                .and_then(|p| p.pointer("/_meta/backmux/owner"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            self.owner_client_id = Some(client_id);
            self.owner_claimed = true;
        }
        let upto_seq = self.event_log.last_seq();
        // Backmux clients historically requested a full replay by omitting
        // the sequence. Standard v2 clients opt into replay with a cursor.
        let replay = !self.clients.get(&client_id).is_some_and(|c| c.standard_resume)
            || params.as_ref().is_some_and(|p| !p["replayFrom"].is_null());
        if replay {
            let job = ReplayJob {
                path: self.event_log.path().to_path_buf(),
                after_seq: extract_replay_from(params.as_ref()),
                upto_seq,
                session_id: self.session_id.clone(),
                synthesize_prompts: !self.standard_v2(),
            };
            let Some(pushed) = self.clients.get(&client_id).map(|c| c.writer.push_replay(job)) else {
                return Ok(());
            };
            if let Err(e) = pushed {
                self.drop_client(client_id, e);
                return Ok(());
            }
        }
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.joined = true;
        }
        self.ever_joined = true;
        if !self.send_turn_state(client_id) { return Ok(()); }
        let markers = replay_complete_notifications(&self.session_id, upto_seq, self.protocol_version);
        for notif in markers {
            if notif["method"] == "session/update" && !replay { continue; }
            if notif["method"] == "_backmux/event" && self.protocol_version == 2 {
                // A live snapshot follows the standard marker even when idle.
                let snapshot = json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":self.session_id,"update":self.foreground.snapshot()
                }});
                if !self.send_json_to(client_id, &snapshot) { return Ok(()); }
            }
            if !self.send_json_to(client_id, &notif) { return Ok(()); }
        }
        let mut result = self.session_result.clone();
        if let Some(obj) = result.as_object_mut() {
            obj.insert("sessionId".to_string(), json!(self.session_id));
        } else {
            result = json!({"sessionId": self.session_id});
        }
        let meta = json!({
            "role": self.client_role(client_id).as_str(),
            "sessionId": self.session_id,
            "segment": self.event_log.segment(),
            "activities": self.activities.iter().collect::<Vec<_>>(),
            "gateway": self.gateway.as_ref().map(|g| g.snapshot()),
            "policyMode": self.policy.mode_str(),
            "policyName": self.policy.policy_name(),
        });
        set_result_backmux_meta(&mut result, meta);
        self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, result));
        if self.is_controller(client_id) {
            self.deliver_pending_a2c(client_id);
        }
        Ok(())
    }

    /// The broker holds one session. An observer gets `-31001` (read-only);
    /// the controller gets `-31002` once any client has joined unless
    /// `_meta.backmux.replace` is true (used by `/clear`), which forwards
    /// `session/new` to the agent to start a fresh session.
    pub(crate) fn handle_session_new(&mut self, client_id: ClientId, id: Option<JsonRpcId>, params: Option<Value>) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        if !self.is_controller(client_id) {
            let resp = JsonRpcResponse::err(req_id, ERR_READ_ONLY_OBSERVER, "read-only observer");
            self.send_json_to(client_id, &resp);
            return Ok(());
        }
        let replace = params
            .as_ref()
            .and_then(|p| p.pointer("/_meta/backmux/replace"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if replace {
            if self.turn_active() || self.pending_new_session.is_some() {
                let resp = JsonRpcResponse::err(
                    req_id,
                    -32002,
                    "a turn is running; cancel it before starting a new session",
                );
                self.send_json_to(client_id, &resp);
                return Ok(());
            }
            if self.agent_exited {
                let resp = JsonRpcResponse::err(req_id, -32603, "agent has exited");
                self.send_json_to(client_id, &resp);
                return Ok(());
            }
            let new_params = SessionNewParams {
                cwd: self.session_cwd.clone(),
                mcp_servers: self.mcp_servers.clone(),
                meta: super::protocol::McpNamespace::from_init(&self.cached_init_result)
                    .meta(self.has_backmux_mcp),
                system_prompt: super::system_prompt::session(
                    self.role.as_deref() != Some("symphony") && super::system_prompt::supported(&self.cached_init_result),
                    self.has_backmux_mcp,
                    self.system_prompt.as_deref(),
                ),
            };
            let params_val = match serde_json::to_value(new_params) {
                Ok(v) => v,
                Err(e) => {
                    let resp = JsonRpcResponse::err(req_id, -32603, format!("serialize error: {e}"));
                    self.send_json_to(client_id, &resp);
                    return Ok(());
                }
            };
            let new_id = self.alloc_agent_req_id();
            self.in_flight_c2a.insert(new_id, (client_id, req_id.clone()));
            self.pending_new_session = Some(new_id);
            let req = json!({
                "jsonrpc": "2.0",
                "id": new_id,
                "method": "session/new",
                "params": params_val,
            });
            if let Err(e) = self.write_agent_json(&req) {
                self.in_flight_c2a.remove(&new_id);
                self.pending_new_session = None;
                let resp = JsonRpcResponse::err(req_id, -32603, format!("agent write failed: {e}"));
                self.send_json_to(client_id, &resp);
            }
            return Ok(());
        }
        if self.ever_joined {
            let resp = JsonRpcResponse::err_with_data(
                req_id, ERR_SESSION_ALREADY_ACTIVE, "session already active", json!({"sessionId": self.session_id}),
            );
            self.send_json_to(client_id, &resp);
            return Ok(());
        }
        self.handle_session_join(client_id, Some(req_id), params)
    }

    /// Refuses client `session/prompt` while a `/clear` `session/new` replace
    /// is still awaiting the agent's reply.
    pub(crate) fn reject_if_replacing(
        &mut self,
        client_id: ClientId,
        method: &str,
        id: Option<&JsonRpcId>,
    ) -> bool {
        if self.pending_new_session.is_some() && method == "session/prompt" {
            if let Some(orig) = id {
                let resp = JsonRpcResponse::err(
                    orig.clone(),
                    -32002,
                    "session is being replaced; retry after /clear finishes",
                );
                self.send_json_to(client_id, &resp);
            }
            return true;
        }
        false
    }

    /// Completes an in-flight `/clear` `session/new` response from the agent:
    /// rotates the event log, clears stale pending agent requests, updates the
    /// active session ID, and records/broadcasts `session_replaced` to all clients.
    /// Returns true when `agent_num` matched the pending `/clear` request.
    pub(crate) fn finish_new_session(&mut self, agent_num: i64, msg: &Value) -> bool {
        if self.pending_new_session != Some(agent_num) {
            return false;
        }
        self.pending_new_session = None;
        let pending_state = self.pending_state.take();
        let Some(result) = msg.get("result") else {
            return true;
        };
        let Some(new_sid) = result.get("sessionId").and_then(Value::as_str) else {
            return true;
        };
        let old_sid = std::mem::replace(&mut self.session_id, new_sid.to_string());
        self.session_result = result.clone();
        self.running_prompts.clear();
        self.foreground = Default::default();
        self.activities = Default::default();
        self.turn_record = None;
        self.reset_operator_primer();
        for perm in self.pending_a2c.drain_permissions() {
            let outcome = json!({"outcome": "cancelled"});
            let resp = JsonRpcResponse::ok(perm.agent_id, json!({"outcome": outcome}));
            let _ = self.write_agent_json(&resp);
        }
        self.pending_a2c.clear();
        if let Err(e) = self.event_log.start_next_segment() {
            eprintln!("backmux: warning: failed to rotate event log on session/new: {e}");
        }
        self.record_and_broadcast_broker_event(json!({
            "type": "session_replaced",
            "old": old_sid,
            "new": new_sid,
            "sessionId": new_sid,
            "reason": "clear",
        }));
        if let Some(state) = pending_state.filter(|p| p["sessionId"] == self.session_id) {
            // Clients could not apply the snapshot until they knew the new ID.
            self.broadcast_to_joined(&json!({"jsonrpc":"2.0","method":"session/update","params":state}));
            self.observe_foreground(&state);
        }
        true
    }

    fn apply_requested_role(&mut self, client_id: ClientId, role_req: &str) {
        if role_req == "controller" {
            self.promote_to_controller(client_id);
        } else if role_req == "observer" && self.controller_id == Some(client_id) {
            self.controller_id = None;
            if let Some(c) = self.clients.get_mut(&client_id) {
                c.role = ClientRole::Observer;
            }
            self.maybe_revert_allow_all(client_id);
            self.deny_open_permissions_without_controller();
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
            self.maybe_revert_allow_all(old_id);
        }
        self.controller_id = Some(client_id);
        if let Some(c) = self.clients.get_mut(&client_id) {
            c.role = ClientRole::Controller;
        }
        let (name, prev_name) = (self.client_name(client_id), self.client_name_value(prev));
        self.record_and_broadcast_broker_event(json!({
            "type": "controller_changed", "controller": client_id, "controllerName": name,
            "previous": prev, "previousName": prev_name
        }));
        prev
    }

    pub(crate) fn try_handle_unregistered_backmux_rpc(
        &mut self,
        client_id: ClientId,
        method: &str,
        id: Option<&JsonRpcId>,
    ) -> bool {
        if let Some(result) = self.mcp.handle(client_id, method, Some(self.has_backmux_mcp)) {
            if let Some(id) = id.cloned() {
                self.send_json_to(client_id, &JsonRpcResponse::ok(id, result));
            }
            return true;
        }
        match method {
            "_backmux/ping" => {
                if let Some(req_id) = id.cloned() {
                    self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, json!({})));
                }
                true
            }
            "_backmux/clients" => {
                self.handle_clients_rpc(client_id, id.cloned());
                true
            }
            "_backmux/shutdown_if_sole" => {
                self.handle_shutdown_if_sole_rpc(client_id, id.cloned());
                true
            }
            m if m.starts_with("_backmux/")
                && !matches!(m, "_backmux/take_control" | "_backmux/set_policy") =>
            {
                if let Some(req_id) = id.cloned() {
                    self.send_json_to(
                        client_id,
                        &JsonRpcResponse::err(req_id, -32601, "method not found"),
                    );
                }
                true
            }
            _ => false,
        }
    }

    pub(crate) fn handle_clients_rpc(&mut self, client_id: ClientId, id: Option<JsonRpcId>) {
        if let Some(req_id) = id {
            let clients = self.clients.values().filter(|c| c.registered).count();
            let joined = self.clients.values().filter(|c| c.joined).count();
            self.send_json_to(
                client_id,
                &JsonRpcResponse::ok(req_id, json!({"clients": clients, "joined": joined})),
            );
        }
    }

    pub(crate) fn handle_shutdown_if_sole_rpc(
        &mut self,
        client_id: ClientId,
        id: Option<JsonRpcId>,
    ) {
        let others = self
            .clients
            .iter()
            .filter(|(&cid, c)| cid != client_id && c.registered)
            .count();
        let shutdown = others == 0;
        if shutdown {
            self.shutdown_requested = true;
        }
        if let Some(req_id) = id {
            self.send_json_to(
                client_id,
                &JsonRpcResponse::ok(
                    req_id,
                    json!({"shutdown": shutdown, "otherClients": others}),
                ),
            );
        }
    }
}
