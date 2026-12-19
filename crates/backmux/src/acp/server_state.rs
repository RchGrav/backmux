//! State machine for the durable ACP broker server.
//!
//! Manages 1 controller + N read-only observers, strict observer allow-listing,
//! per-client request ID remapping in both directions, pending `a2c` request
//! preservation across disconnects/handovers, bounded per-client queues,
//! replay queued for each client's writer thread, and clean agent-exit
//! draining. The client handshake handlers are in `server_join.rs`; prompts,
//! turn state, and client names are in `server_turns.rs`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{json, Value};

use crate::acp::agent_writer::AgentWriteTx;
use crate::acp::client::AcpError;
use crate::acp::event_log::{EventDir, EventLog, EventRecord};
use crate::acp::policy::BrokerPolicy;
use crate::acp::protocol::{
    JsonRpcId, JsonRpcResponse, McpServerConfig, ERR_READ_ONLY_OBSERVER,
};
use crate::acp::queue::{now_ms, FileStamp, QueuedMsg};
use crate::acp::server_client::{flush_and_join_all, ClientHandle, ClientRole, ClientWriter, PushError, CLIENT_WRITE_TIMEOUT};
pub use crate::acp::server_client::ClientId;
use crate::acp::server_perms::PendingA2cQueue;
use crate::acp::server_policy::BrokerPolicyOpts;
use crate::acp::server_replay::{attach_backmux_meta, broker_event_notification, is_observer_allowed_method};

/// In-flight `_backmux/msg` write awaiting confirmation so failure reverts it once.
pub(crate) struct PendingMsgWrite { pub msg_id: String, pub agent_id: i64, pub use_steering: bool }

/// Central single-threaded coordinator state for an ACP broker instance.
pub struct BrokerState {
    pub(crate) agent_tx: AgentWriteTx,
    pub(crate) event_log: EventLog,
    pub(crate) cached_init_result: Value,
    pub(crate) gateway: Option<crate::bmux::gateway::monitor::Monitor>,
    pub(crate) system_prompt: Option<String>,
    pub(crate) protocol_version: u32,
    pub(crate) session_id: String,
    pub(crate) session_result: Value,
    pub(crate) clients: HashMap<ClientId, ClientHandle>,
    pub(crate) controller_id: Option<ClientId>,
    pub(crate) ever_joined: bool,
    pub(crate) next_agent_req_id: i64,
    pub(crate) next_broker_req_id: i64,
    pub(crate) next_write_id: u64,
    pub(crate) in_flight_c2a: HashMap<i64, (ClientId, JsonRpcId)>,
    pub(crate) pending_a2c: PendingA2cQueue,
    /// Agent request IDs of forwarded prompts that have no response yet.
    pub(crate) running_prompts: HashSet<i64>,
    pub(crate) activities: super::activity::Activities,
    pub(crate) foreground: super::lifecycle::Foreground,
    pub(crate) pending_state: Option<Value>,
    /// The `turn_started` record of the running turn.
    pub(crate) turn_record: Option<EventRecord>,
    /// Agent request ID of an in-flight controller `/clear` `session/new` request.
    pub(crate) pending_new_session: Option<i64>,
    pub(crate) store_dir: PathBuf,
    pub(crate) broker_id: String,
    pub(crate) mcp: super::server::mcp::Observations,
    pub(crate) has_backmux_mcp: bool,
    pub(crate) session_cwd: String,
    pub(crate) mcp_servers: Vec<McpServerConfig>,
    pub(crate) agent_exited: bool,
    pub(crate) writer_dead: bool,
    pub(crate) writer_backpressured: bool,
    pub(crate) warned_malformed: bool,
    pub(crate) last_queue_stamp: Option<FileStamp>,
    pub(crate) pending_msg_writes: HashMap<u64, PendingMsgWrite>,
    pub(crate) in_flight_msgs: HashMap<i64, QueuedMsg>,
    pub(crate) delivered_keys: HashMap<String, String>,
    pub(crate) delivered_ids: HashSet<String>,
    pub(crate) msg_sent_at: VecDeque<Instant>,
    pub(crate) policy: BrokerPolicy,
    pub(crate) launch_policy: BrokerPolicy,
    pub(crate) allow_all_owner: Option<ClientId>,
    pub(crate) home_dir: PathBuf,
    pub(crate) shared_policy: Option<Arc<Mutex<BrokerPolicy>>>,
    pub(crate) role: Option<String>,
    pub(crate) cwd: String,
    pub(crate) operator_primer_pending: bool,
    pub(crate) project_primer_pending: bool,
    pub(crate) owner_client_id: Option<ClientId>,
    pub(crate) owner_claimed: bool,
    pub(crate) shutdown_requested: bool,
}

impl BrokerState {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        agent_tx: AgentWriteTx,
        event_log: EventLog,
        cached_init_result: Value,
        protocol_version: u32,
        session_id: String,
        session_result: Value,
        initial_agent_req_id: i64,
        store_dir: PathBuf,
        broker_id: String,
        has_backmux_mcp: bool,
        session_cwd: String,
        mcp_servers: Vec<McpServerConfig>,
        msg_sent_at: VecDeque<Instant>,
        warned_malformed: bool,
        delivered_keys: HashMap<String, String>,
        delivered_ids: HashSet<String>,
        policy_opts: BrokerPolicyOpts,
    ) -> Self {
        Self {
            agent_tx,
            event_log,
            cached_init_result,
            gateway: None,
            system_prompt: None,
            protocol_version,
            session_id,
            session_result,
            clients: HashMap::new(),
            controller_id: None,
            ever_joined: false,
            next_agent_req_id: initial_agent_req_id,
            next_broker_req_id: 1,
            next_write_id: 1,
            in_flight_c2a: HashMap::new(),
            pending_a2c: PendingA2cQueue::default(),
            running_prompts: HashSet::new(),
            activities: Default::default(),
            foreground: Default::default(),
            pending_state: None,
            turn_record: None,
            pending_new_session: None,
            store_dir,
            broker_id,
            mcp: Default::default(),
            has_backmux_mcp,
            session_cwd,
            mcp_servers,
            agent_exited: false,
            writer_dead: false,
            writer_backpressured: false,
            warned_malformed,
            last_queue_stamp: None,
            pending_msg_writes: HashMap::new(),
            in_flight_msgs: HashMap::new(),
            delivered_keys,
            delivered_ids,
            msg_sent_at,
            policy: policy_opts.policy.clone(),
            launch_policy: policy_opts.policy,
            allow_all_owner: None,
            home_dir: policy_opts.home_dir,
            shared_policy: policy_opts.shared_policy,
            role: None,
            cwd: String::new(),
            operator_primer_pending: false,
            project_primer_pending: false,
            owner_client_id: None,
            owner_claimed: false,
            shutdown_requested: false,
        }
    }

    /// Adds a connection. It takes a role only when it sends its first
    /// message (`register_client`), so a liveness probe changes nothing.
    pub fn handle_client_connected(&mut self, client_id: ClientId, writer: ClientWriter) {
        let handle = ClientHandle { writer, role: ClientRole::Observer, joined: false, standard_resume: false, registered: false, name: None };
        self.clients.insert(client_id, handle);
    }

    /// Registers a client at its first message: it becomes the controller
    /// when no client holds control.
    fn register_client(&mut self, client_id: ClientId) {
        let no_controller = self.controller_id.is_none();
        let Some(c) = self.clients.get_mut(&client_id) else {
            return;
        };
        if c.registered {
            return;
        }
        c.registered = true;
        if no_controller {
            c.role = ClientRole::Controller;
            self.controller_id = Some(client_id);
        }
    }

    /// A client's connection ended. A write that failed first is reported as
    /// `client_closed`; a controller's end records `controller_changed`.
    pub fn handle_client_disconnected(&mut self, client_id: ClientId) {
        self.mcp.remove(client_id);
        if self.clients.get(&client_id).is_some_and(|c| c.writer.queue.write_failed()) {
            self.drop_client(client_id, PushError::Closed);
            return;
        }
        let name = self.client_name(client_id);
        if let Some(handle) = self.clients.remove(&client_id) {
            handle.writer.abort();
        }
        self.pending_a2c.clear_client(client_id);
        if self.owner_client_id == Some(client_id) {
            self.owner_client_id = None;
            if self.clients.values().filter(|c| c.registered).count() == 0 {
                self.shutdown_requested = true;
            }
        }
        if self.controller_id == Some(client_id) {
            self.controller_id = None;
            self.maybe_revert_allow_all(client_id);
            self.deny_open_permissions_without_controller();
            self.record_and_broadcast_broker_event(json!({
                "type": "controller_changed",
                "controller": Value::Null,
                "controllerName": Value::Null,
                "previous": client_id,
                "previousName": name
            }));
        }
    }

    /// Handles clean agent exit: preserves any unconfirmed `_backmux/msg` writes
    /// in `.acp.queue`, logs `agent_exited`, fails every open `c2a` client
    /// request with `-32603`, and flushes + joins all client writers.
    pub fn handle_agent_exited(&mut self, code: Option<i32>, signal: Option<i32>) {
        self.agent_exited = true;
        self.fail_pending_msg_writes_on_exit();
        let exit_data = json!({"code": code, "signal": signal});
        self.end_turn_on_exit();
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
        let writers = self.clients.drain().map(|(_, h)| h.writer).collect();
        flush_and_join_all(writers, CLIENT_WRITE_TIMEOUT);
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
            self.register_client(client_id);
            return self.handle_client_response(client_id, val);
        }
        let Some(method) = val.get("method").and_then(Value::as_str).map(str::to_string) else {
            self.send_json_to(client_id, &JsonRpcResponse::err(JsonRpcId::Null, -32600, "invalid JSON-RPC message"));
            return Ok(());
        };
        let id = val.get("id").and_then(|v| serde_json::from_value::<JsonRpcId>(v.clone()).ok());
        if method == "_backmux/msg" {
            return self.handle_msg_rpc(client_id, id, val.get("params"));
        }
        if self.try_handle_unregistered_backmux_rpc(client_id, &method, id.as_ref()) {
            return Ok(());
        }
        self.register_client(client_id);
        let params = val.get("params").cloned();
        match method.as_str() {
            "$/cancel_request" if id.is_none() => self.withdraw_client_request(client_id, &val["params"]),
            "initialize" => self.handle_initialize(client_id, id, params),
            "_backmux/take_control" => self.handle_take_control(client_id, id),
            "_backmux/set_policy" => self.handle_set_policy(client_id, id, params),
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
            if msg["method"] == "$/cancel_request" {
                return self.withdraw_agent_request(&msg["params"]);
            }
            let mut notif = msg;
            if notif.get("method").and_then(Value::as_str) == Some("session/update") {
                attach_backmux_meta(&mut notif, json!({"seq": rec.seq, "ts_ms": rec.ts_ms}));
            }
            self.broadcast_to_joined(&notif);
            if notif["method"] == "session/update" {
                let p = &notif["params"];
                if let Some(sid) = p["sessionId"].as_str() {
                    if sid == self.session_id || self.activities.child(sid).is_some() {
                        self.activities.observe(sid, &p["update"]);
                    }
                    if sid == self.session_id && self.session_result.is_object() && p["update"]["sessionUpdate"] == "config_option_update"
                        && p["update"]["configOptions"].is_array() {
                        self.session_result["configOptions"] = p["update"]["configOptions"].clone();
                    }
                }
                self.observe_foreground(p);
            }
            return Ok(());
        }
        if has_method && has_id {
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("").to_string();
            let Ok(agent_id) = serde_json::from_value::<JsonRpcId>(msg["id"].clone()) else {
                return Ok(());
            };
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            let tool_call = super::activity::permission_call(&params);
            if method == "session/request_permission" {
                if params["subject"]["type"] == "tool_call" {
                    let mut update=tool_call.clone();
                    if update.is_object() {
                        update["sessionUpdate"]=json!("tool_call_update");
                        let sid=params["sessionId"].as_str().unwrap_or(&self.session_id);
                        self.activities.observe(sid,&update);
                    }
                }
                if self.try_auto_answer_permission(&agent_id, &params) { return Ok(()); }
            }
            self.pending_a2c.push(agent_id, method.clone(), params);
            if let Some(cid) = self.joined_controller_id() {
                self.deliver_pending_a2c(cid);
            }
            // Observers never get the request; this event tells them the
            // session waits for the controller.
            if method == "session/request_permission" {
                self.record_and_broadcast_broker_event(json!({
                    "type": "permission_requested", "sessionId": self.session_id,
                    "toolCall": tool_call, "controller": self.controller_id,
                    "controllerName": self.client_name_value(self.controller_id)
                }));
            }
            return Ok(());
        }
        if let Some(agent_num) = msg.get("id").and_then(Value::as_i64) {
            let agent_err = msg.get("error").map(super::error::rpc_message);
            self.confirm_in_flight_msg(agent_num, agent_err.as_deref());
            let replaced = self.finish_new_session(agent_num, &msg);
            // Some agents return the updated options only to the requester.
            // Retain that snapshot for clients that join later.
            if !replaced && msg["result"]["configOptions"].is_array() && self.session_result.is_object() {
                self.session_result["configOptions"] = msg["result"]["configOptions"].clone();
            }
            let was_prompt = self.running_prompts.contains(&agent_num);
            let turn_ended = self.prompt_answered(agent_num, &msg);
            if let Some((client_id, orig_id)) = self.in_flight_c2a.remove(&agent_num) {
                // Antigravity ends the previous request at a tool boundary.
                // Continue the controller's turn on the inserted prompt so
                // synchronous callers receive the final output. Message
                // receipts above still follow their own wire request IDs.
                if was_prompt && !turn_ended && msg["result"]["stopReason"] == "end_turn"
                    && self.agy_prompt_insertion()
                {
                    let next = self.in_flight_msgs.keys().copied()
                        .filter(|id| *id > agent_num && !self.in_flight_c2a.contains_key(id))
                        .max();
                    if let Some(next) = next {
                        self.in_flight_c2a.insert(next, (client_id, orig_id));
                        return Ok(());
                    }
                }
                let mut resp = msg;
                resp["id"] = serde_json::to_value(orig_id).unwrap_or(Value::Null);
                self.send_json_to(client_id, &resp);
            }
            if turn_ended || replaced {
                self.try_start_next_drain();
            }
        }
        Ok(())
    }

    fn handle_client_forward(&mut self, client_id: ClientId, method: &str, id: Option<JsonRpcId>, mut val: Value) -> Result<(), AcpError> {
        if !self.is_controller(client_id) && !is_observer_allowed_method(method) {
            let resp = JsonRpcResponse::err(id.unwrap_or(JsonRpcId::Null), ERR_READ_ONLY_OBSERVER, "read-only observer");
            self.send_json_to(client_id, &resp);
            return Ok(());
        }
        if self.reject_if_replacing(client_id, method, id.as_ref()) { return Ok(()); }
        if self.standard_v2() && !self.activities.allowed(&self.session_id, method, &val["params"]) {
            if let Some(id) = id {
                self.send_json_to(client_id, &JsonRpcResponse::err(id, -32602,
                    "The session or activity does not support this request."));
            }
            return Ok(());
        }

        let mut agent_id = None;
        if let Some(orig_id) = id {
            let new_id = self.alloc_agent_req_id();
            self.in_flight_c2a.insert(new_id, (client_id, orig_id));
            val["id"] = json!(new_id);
            agent_id = Some(new_id);
        }
        // Write to the bounded agent queue BEFORE logging so a refused prompt
        // is never recorded in the event log or broadcast as sent.
        let (send_val, injected) = self.prepare_agent_forward(method, &val);
        if let Err(e) = self.write_agent_json(&send_val) {
            if matches!(e, AcpError::Closed) {
                self.mark_writer_dead();
            }
            eprintln!("backmux: warning: failed to forward request to agent: {e}");
            if let Some(aid) = agent_id {
                if let Some((cid, orig_id)) = self.in_flight_c2a.remove(&aid) {
                    self.send_json_to(cid, &JsonRpcResponse::err(orig_id, -32603, e.to_string()));
                }
            }
            return Ok(());
        }
        if injected { self.primer_sent(); }
        let rec = match self.event_log.append(EventDir::C2a, val.clone()) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("backmux: warning: failed to append c2a message to event log: {e}");
                EventRecord { seq: self.event_log.last_seq(), ts_ms: now_ms(), dir: EventDir::C2a, msg: val.clone() }
            }
        };
        if method == "session/prompt" {
            self.prompt_forwarded(Some(client_id), &rec, agent_id);
        }

        // Standard v2 agents cancel individual requests. Background permissions
        // can remain open after foreground work ends.
        if method == "session/cancel" && !self.standard_v2() {
            for perm in self.pending_a2c.drain_permissions() {
                let outcome = json!({"outcome": "cancelled"});
                let resp = JsonRpcResponse::ok(perm.agent_id, json!({"outcome": outcome}));
                if let Err(e) = self.write_agent_json(&resp) {
                    if matches!(e, AcpError::Closed) {
                        self.mark_writer_dead();
                    }
                    eprintln!("backmux: warning: failed to send permission cancel to agent: {e}");
                    continue;
                }
                if let Ok(resp_val) = serde_json::to_value(&resp) {
                    if let Err(e) = self.event_log.append(EventDir::C2a, resp_val) {
                        eprintln!("backmux: warning: failed to append permission cancel to log: {e}");
                    }
                }
                self.record_and_broadcast_broker_event(json!({
                    "type": "permission_answered",
                    "sessionId": self.session_id,
                    "toolCall": perm.params.get("toolCall").cloned().unwrap_or(Value::Null),
                    "decidedBy": "cancel",
                    "outcome": outcome,
                    "answeredBy": client_id,
                    "answeredByName": self.client_name(client_id)
                }));
            }
        }
        Ok(())
    }

    /// Logs a broker event and sends it to every joined client. On event-log
    /// write failure, logs a diagnostic to stderr and broadcasts both the event
    /// and an `event_log_error` notice so callers and operators see the failure.
    pub(crate) fn record_and_broadcast_broker_event(&mut self, event: Value) -> Option<EventRecord> {
        match self.event_log.append(EventDir::Broker, event.clone()) {
            Ok(rec) => {
                self.broadcast_to_joined(&broker_event_notification(&rec, &self.session_id, false));
                Some(rec)
            }
            Err(e) => {
                eprintln!("backmux: warning: failed to append broker event to log: {e}");
                let seq = self.event_log.last_seq();
                let ts_ms = now_ms();
                for msg in [event, json!({"type": "event_log_error", "error": e.to_string()})] {
                    let rec = EventRecord { seq, ts_ms, dir: EventDir::Broker, msg };
                    self.broadcast_to_joined(&broker_event_notification(&rec, &self.session_id, false));
                }
                None
            }
        }
    }

    /// Removes a client whose push failed, and records why: `client_overflow`
    /// for a full queue, `client_closed` for a closed socket or a failed
    /// write. A controller's removal also records `controller_changed`.
    pub(crate) fn drop_client(&mut self, client_id: ClientId, why: PushError) {
        self.mcp.remove(client_id);
        let Some(handle) = self.clients.remove(&client_id) else {
            return;
        };
        handle.writer.abort();
        self.pending_a2c.clear_client(client_id);
        if !handle.registered {
            return;
        }
        let kind = match why {
            PushError::Overflow => "client_overflow",
            PushError::Closed => "client_closed",
        };
        let name = handle.name.unwrap_or_else(|| format!("editor {client_id}"));
        self.record_and_broadcast_broker_event(json!({"type": kind, "clientId": client_id, "clientName": name}));
        if self.owner_client_id == Some(client_id) {
            self.owner_client_id = None;
            // Only auto-shutdown on a closed socket, not slow-consumer queue overflow.
            if matches!(why, PushError::Closed)
                && self.clients.values().filter(|c| c.registered).count() == 0
            {
                self.shutdown_requested = true;
            }
        }
        if self.controller_id == Some(client_id) {
            self.controller_id = None;
            self.maybe_revert_allow_all(client_id);
            self.deny_open_permissions_without_controller();
            self.record_and_broadcast_broker_event(json!({
                "type": "controller_changed",
                "controller": Value::Null,
                "controllerName": Value::Null,
                "previous": client_id,
                "previousName": name
            }));
        }
    }

    pub(crate) fn is_controller(&self, client_id: ClientId) -> bool { self.controller_id == Some(client_id) }
    pub(crate) fn joined_controller_id(&self) -> Option<ClientId> {
        self.controller_id.filter(|cid| self.clients.get(cid).is_some_and(|c| c.joined))
    }
    pub(crate) fn client_role(&self, client_id: ClientId) -> ClientRole {
        self.clients.get(&client_id).map(|c| c.role).unwrap_or(ClientRole::Observer)
    }
    pub(crate) fn alloc_agent_req_id(&mut self) -> i64 {
        let id = self.next_agent_req_id;
        self.next_agent_req_id += 1;
        id
    }
}
