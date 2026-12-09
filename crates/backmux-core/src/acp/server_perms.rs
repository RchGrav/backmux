//! Pending `session/request_permission` queue for the durable ACP broker.
//!
//! Keeps unanswered permission requests across controller disconnects and
//! handovers (never auto-approving), and re-issues them to the active
//! controller with fresh broker-assigned JSON-RPC request IDs.

use serde_json::{json, Value};

use crate::acp::protocol::JsonRpcId;
use crate::acp::server_state::ClientId;

pub(crate) struct PendingPermission {
    pub agent_id: JsonRpcId,
    pub params: Value,
    pub sent_to: Option<(ClientId, JsonRpcId)>,
}

#[derive(Default)]
pub(crate) struct PermissionQueue {
    items: Vec<PendingPermission>,
}

impl PermissionQueue {
    pub fn push(&mut self, agent_id: JsonRpcId, params: Value) {
        self.items.push(PendingPermission {
            agent_id,
            params,
            sent_to: None,
        });
    }

    /// Marks permissions previously sent to `client_id` as unsent so they are
    /// re-delivered when a controller attaches or takes control.
    pub fn clear_client(&mut self, client_id: ClientId) {
        for perm in &mut self.items {
            if matches!(perm.sent_to, Some((cid, _)) if cid == client_id) {
                perm.sent_to = None;
            }
        }
    }

    /// Assigns fresh broker request IDs for every queued permission not yet
    /// sent to `controller_id`, returning the JSON-RPC requests to transmit.
    pub fn prepare_for_controller(
        &mut self,
        controller_id: ClientId,
        next_broker_req_id: &mut i64,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        for perm in &mut self.items {
            if matches!(perm.sent_to, Some((cid, _)) if cid == controller_id) {
                continue;
            }
            let bid = JsonRpcId::Number(*next_broker_req_id);
            *next_broker_req_id += 1;
            perm.sent_to = Some((controller_id, bid.clone()));
            out.push(json!({
                "jsonrpc": "2.0",
                "id": bid,
                "method": "session/request_permission",
                "params": perm.params
            }));
        }
        out
    }

    /// Pops the pending permission matching `(client_id, resp_id)`, if any.
    pub fn take_matching(
        &mut self,
        client_id: ClientId,
        resp_id: &JsonRpcId,
    ) -> Option<PendingPermission> {
        let idx = self.items.iter().position(|p| {
            matches!(&p.sent_to, Some((cid, bid)) if *cid == client_id && bid == resp_id)
        })?;
        Some(self.items.remove(idx))
    }
}
