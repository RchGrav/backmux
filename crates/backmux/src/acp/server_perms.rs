//! Pending agent-to-client (`a2c`) request queue for the durable ACP broker.
//!
//! Holds all unanswered `a2c` requests (`session/request_permission`, `fs/*`,
//! `terminal/*`, etc.) across controller disconnects and control handovers.
//! The broker assigns new request IDs on handover. Policy decisions,
//! cancellation and loss of the controller can resolve pending permissions.

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::event_log::EventDir;
use crate::acp::protocol::{JsonRpcId, JsonRpcResponse, ERR_READ_ONLY_OBSERVER};
use crate::acp::server_state::{BrokerState, ClientId};

pub(crate) struct PendingA2cRequest {
    pub agent_id: JsonRpcId,
    pub method: String,
    pub params: Value,
    pub sent_to: Option<(ClientId, JsonRpcId)>,
}

#[derive(Default)]
pub(crate) struct PendingA2cQueue {
    items: Vec<PendingA2cRequest>,
}

impl PendingA2cQueue {
    pub fn push(&mut self, agent_id: JsonRpcId, method: String, params: Value) {
        self.items.push(PendingA2cRequest {
            agent_id,
            method,
            params,
            sent_to: None,
        });
    }

    /// Marks requests previously sent to `client_id` as unsent so they are
    /// re-delivered when a controller attaches or takes control.
    pub fn clear_client(&mut self, client_id: ClientId) {
        for req in &mut self.items {
            if matches!(req.sent_to, Some((cid, _)) if cid == client_id) {
                req.sent_to = None;
            }
        }
    }

    /// Drops all pending agent-to-client requests (used when replacing a session).
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Assigns fresh broker request IDs for every queued `a2c` request not yet
    /// sent to `controller_id`, returning the JSON-RPC requests to transmit.
    pub fn prepare_for_controller(
        &mut self,
        controller_id: ClientId,
        next_broker_req_id: &mut i64,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        for req in &mut self.items {
            if matches!(req.sent_to, Some((cid, _)) if cid == controller_id) {
                continue;
            }
            let bid = JsonRpcId::Number(*next_broker_req_id);
            *next_broker_req_id += 1;
            req.sent_to = Some((controller_id, bid.clone()));
            out.push(json!({
                "jsonrpc": "2.0",
                "id": bid,
                "method": req.method,
                "params": req.params
            }));
        }
        out
    }

    /// Pops the pending request matching `(client_id, resp_id)`, if any.
    pub fn take_matching(
        &mut self,
        client_id: ClientId,
        resp_id: &JsonRpcId,
    ) -> Option<PendingA2cRequest> {
        let idx = self.items.iter().position(|r| {
            matches!(&r.sent_to, Some((cid, bid)) if *cid == client_id && bid == resp_id)
        })?;
        Some(self.items.remove(idx))
    }

    /// Re-inserts a pending request at the front when writing its answer failed.
    pub fn push_front(&mut self, req: PendingA2cRequest) {
        self.items.insert(0, req);
    }

    /// Removes and returns all pending `session/request_permission` requests
    /// (used when `session/cancel` cancels an active turn).
    pub fn drain_permissions(&mut self) -> Vec<PendingA2cRequest> {
        self.drain_matching_permissions(|_| true)
    }

    /// Removes and returns pending `session/request_permission` requests that
    /// satisfy `pred`, preserving all other pending requests in order.
    pub fn drain_matching_permissions(
        &mut self,
        mut pred: impl FnMut(&PendingA2cRequest) -> bool,
    ) -> Vec<PendingA2cRequest> {
        let mut drained = Vec::new();
        let mut kept = Vec::new();
        for req in self.items.drain(..) {
            if req.method == "session/request_permission" && pred(&req) {
                drained.push(req);
            } else {
                kept.push(req);
            }
        }
        self.items = kept;
        drained
    }
}

impl BrokerState {
    pub(crate) fn handle_client_response(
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
            if let Err(e) = self.write_agent_json(&val) {
                if matches!(e, AcpError::Closed) {
                    self.mark_writer_dead();
                }
                let err_msg = e.to_string();
                let method = req.method.clone();
                let tool_call = super::activity::permission_call(&req.params);
                // Restore the pending request so a transient write failure never drops it.
                self.pending_a2c.push_front(req);
                eprintln!("backmux: warning: failed to forward client response to agent: {err_msg}");
                if method == "session/request_permission" {
                    self.record_and_broadcast_broker_event(json!({
                        "type": "permission_answer_failed",
                        "sessionId": self.session_id,
                        "toolCall": tool_call,
                        "error": err_msg
                    }));
                }
                return Ok(());
            }
            if let Err(e) = self.event_log.append(EventDir::C2a, val.clone()) {
                eprintln!("backmux: warning: failed to append client response to log: {e}");
            }

            if req.method == "session/request_permission" {
                let outcome = val
                    .get("result")
                    .and_then(|r| r.get("outcome").cloned().or_else(|| Some(r.clone())))
                    .or_else(|| val.get("error").cloned())
                    .unwrap_or(Value::Null);
                self.record_and_broadcast_broker_event(json!({
                    "type": "permission_answered",
                    "sessionId": self.session_id,
                    "toolCall": super::activity::permission_call(&req.params),
                    "decidedBy": "client",
                    "outcome": outcome,
                    "answeredBy": client_id,
                    "answeredByName": self.client_name(client_id)
                }));
            }
        }
        Ok(())
    }

    pub(crate) fn deliver_pending_a2c(&mut self, controller_id: ClientId) {
        for req in self.pending_a2c.prepare_for_controller(controller_id, &mut self.next_broker_req_id) {
            if !self.send_json_to(controller_id, &req) {
                break;
            }
        }
    }
}

impl BrokerState {
    /// A client request ID is local to its connection. Never forward a
    /// cancellation for an unknown ID or a different client's request.
    pub(crate) fn withdraw_client_request(&mut self, client: ClientId, params: &Value) -> Result<(), AcpError> {
        let Some(id) = params.get("requestId").and_then(|v| serde_json::from_value::<JsonRpcId>(v.clone()).ok()) else {
            return Ok(());
        };
        let Some((&agent, _)) = self.in_flight_c2a.iter().find(|(_, (cid, rid))| *cid == client && *rid == id) else {
            return Ok(());
        };
        let notice = json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":agent}});
        self.write_agent_json(&notice)?;
        self.event_log.append(EventDir::C2a,notice)?;
        Ok(())
    }

    /// Remove the request before notifying the controller. A late reply or
    /// repeated cancellation then cannot resolve it a second time.
    pub(crate) fn withdraw_agent_request(&mut self, params: &Value) -> Result<(), AcpError> {
        let Some(id) = params.get("requestId").and_then(|v| serde_json::from_value::<JsonRpcId>(v.clone()).ok()) else {
            return Ok(());
        };
        let Some(index) = self.pending_a2c.items.iter().position(|r| r.agent_id == id) else {
            return Ok(());
        };
        let pending = &self.pending_a2c.items[index];
        let permission = pending.method == "session/request_permission";
        let outcome = json!({"outcome":"cancelled"});
        let response = if permission {
            JsonRpcResponse::ok(id,json!({"outcome":outcome}))
        } else if pending.method == "elicitation/create" {
            JsonRpcResponse::ok(id,json!({"action":"cancel"}))
        } else {
            JsonRpcResponse::err(id,-32800,"Request cancelled.")
        };
        self.write_agent_json(&response)?;
        let req = self.pending_a2c.items.remove(index);
        if let Some((client,rid))=req.sent_to {
            self.send_json_to(client,&json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":rid}}));
        }
        self.event_log.append(EventDir::C2a,serde_json::to_value(&response).map_err(|e| AcpError::Json(e.to_string()))?)?;
        if permission {
            self.record_and_broadcast_broker_event(json!({
                "type":"permission_answered","decidedBy":"cancel","sessionId":self.session_id,
                "toolCall":super::activity::permission_call(&req.params),"outcome":outcome
            }));
        }
        Ok(())
    }
}
