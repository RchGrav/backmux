//! Pending agent-to-client (`a2c`) request queue for the durable ACP broker.
//!
//! Holds all unanswered `a2c` requests (`session/request_permission`, `fs/*`,
//! `terminal/*`, etc.) across controller disconnects and control handovers.
//! Pending requests are never dropped or auto-approved; they are re-issued to
//! the next controller with fresh broker-assigned JSON-RPC request IDs.

use serde_json::{json, Value};

use crate::acp::protocol::JsonRpcId;
use crate::acp::server_state::ClientId;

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

    /// Removes and returns all pending `session/request_permission` requests
    /// (used when `session/cancel` cancels an active turn).
    pub fn drain_permissions(&mut self) -> Vec<PendingA2cRequest> {
        let mut drained = Vec::new();
        let mut kept = Vec::new();
        for req in self.items.drain(..) {
            if req.method == "session/request_permission" {
                drained.push(req);
            } else {
                kept.push(req);
            }
        }
        self.items = kept;
        drained
    }
}
