//! Phase-2 broker `_backmux/msg` RPC handler, ordered agent-stdin dispatch,
//! request-ID delivery confirmation, self-write stamp tracking, and draining.

use serde_json::{json, Value};

use crate::acp::agent_writer::MAX_AGENT_WRITE_BYTES;
use crate::acp::client::AcpError;
use crate::acp::event_log::{EventDir, EventRecord};
use crate::acp::msg_client::validate_prompt_line_size;
use crate::acp::msgs_log::{append_msgs_history, resolve_unique_msg_id_with_set};
use crate::acp::protocol::{JsonRpcId, JsonRpcResponse, ERR_MSG_QUEUE_FULL, ERR_MSG_RATE_LIMIT};
use crate::acp::queue::{
    file_stamp, find_duplicate_key_pos, generate_idempotency_key, now_ms, queue_path,
    remove_queued_msg, reset_msgs_to_pending, set_queued_msg_state, MsgState, QueueError,
    QueueLock, QueuedMsg, MAX_QUEUE_BYTES, MAX_QUEUE_LEN,
};
use crate::acp::server_client::ClientId;
use crate::acp::server_pre_init::{
    check_and_record_rate, format_msg_prompt_text, mask_json_value, parse_msg_params,
    recipient_label_in, steering_advertised_in, warn_malformed_once,
};
use crate::acp::server_state::{BrokerState, PendingMsgWrite};

const WRITER_DEAD_REASON: &str = "agent is not reading input; queued for its next start";

enum DispatchOutcome {
    Sent,
    Queued,
    TooLarge(String),
}

impl BrokerState {
    pub(crate) fn mark_writer_dead(&mut self) {
        if !self.writer_dead {
            self.writer_dead = true;
            eprintln!(
                "backmux: warning: agent closed standard input; future messages will queue for its next start"
            );
        }
    }

    fn recipient_label(&self) -> String {
        recipient_label_in(&self.store_dir, &self.broker_id)
    }

    fn build_agent_msg_request(&mut self, entry: &QueuedMsg, use_steering: bool, queued: bool) -> (i64, Value) {
        let recipient = self.recipient_label();
        let route = if queued { "queued" } else if use_steering { "steered" } else { "direct" };
        let prompt_text = format_msg_prompt_text(entry, &recipient, self.mcp.message_tool(), route);
        let agent_id = self.alloc_agent_req_id();
        let mut msg_meta = json!({
            "id": entry.id,
            "from": entry.from,
            "fromId": entry.from_id,
            "operator": entry.operator,
            "reply": entry.reply,
            "route": route,
        });
        if let Some(p) = &entry.payload {
            msg_meta["payload"] = p.clone();
        }
        let mut params = json!({
            "sessionId": self.session_id,
            "prompt": [{"type": "text", "text": prompt_text}],
            "_meta": {"backmux": {"msg": msg_meta}}
        });
        if !use_steering && self.protocol_version >= 2 {
            params["idempotencyKey"] = json!(entry.effective_idempotency_key());
        }
        let method = if use_steering { "_session/steering" } else { "session/prompt" };
        let req = json!({"jsonrpc": "2.0", "id": agent_id, "method": method, "params": params});
        (agent_id, req)
    }

    /// Handles `QueueWatcher` notifications, ignoring our own rewrites by
    /// comparing the current `.acp.queue` `FileStamp` with `last_queue_stamp`.
    pub(crate) fn handle_queue_tick(&mut self) {
        if self.agent_exited || self.writer_dead || self.writer_backpressured {
            return;
        }
        let Ok(qp) = queue_path(&self.store_dir, &self.broker_id) else {
            return;
        };
        let cur = file_stamp(&qp);
        if cur.is_none() || cur == self.last_queue_stamp {
            return;
        }
        self.last_queue_stamp = cur;
        self.try_start_next_drain();
    }

    fn lookup_delivered_key(&self, key: &str) -> Option<String> {
        if key.is_empty() {
            return None;
        }
        self.delivered_keys.get(key).cloned()
    }

    fn queued_reply_json(&self, id: &str, pos: usize) -> Value {
        if self.writer_dead {
            json!({"id": id, "status": "queued", "position": pos, "reason": WRITER_DEAD_REASON})
        } else {
            json!({"id": id, "status": "queued", "position": pos})
        }
    }

    /// Handles `_backmux/msg` without registering the caller as controller/observer.
    /// Deduplicates strictly on `idempotencyKey` (including already-delivered keys),
    /// reassigns colliding 6-hex IDs, and replies immediately once `fsync`ed.
    pub(crate) fn handle_msg_rpc(
        &mut self,
        client_id: ClientId,
        id: Option<JsonRpcId>,
        params: Option<&Value>,
    ) -> Result<(), AcpError> {
        let req_id = id.unwrap_or(JsonRpcId::Null);
        let parsed = match parse_msg_params(params) {
            Ok(p) => p,
            Err(msg) => {
                self.send_json_to(client_id, &JsonRpcResponse::err(req_id, -32602, msg));
                return Ok(());
            }
        };
        let lock = match QueueLock::exclusive(&self.store_dir, &self.broker_id) {
            Ok(l) => l,
            Err(e) => {
                self.send_json_to(client_id, &JsonRpcResponse::err(req_id, -32603, e.to_string()));
                return Ok(());
            }
        };
        let mut snap = match lock.read_snapshot() {
            Ok(s) => s,
            Err(e) => {
                self.send_json_to(client_id, &JsonRpcResponse::err(req_id, -32603, e.to_string()));
                return Ok(());
            }
        };
        warn_malformed_once(
            &mut self.warned_malformed,
            snap.malformed_count,
            &self.store_dir,
            &self.broker_id,
        );
        if let Some(key) = parsed.idempotency_key.as_deref() {
            if let Some(i) = find_duplicate_key_pos(&snap.entries, key) {
                let dup = &snap.entries[i];
                let body = if dup.state == MsgState::Sending && self.is_active_msg(&dup.id) {
                    json!({"id": dup.id, "status": "sent"})
                } else {
                    let pos = snap.entries[..=i]
                        .iter()
                        .filter(|e| !self.is_active_msg(&e.id))
                        .count()
                        .max(1);
                    self.queued_reply_json(&dup.id, pos)
                };
                self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, body));
                return Ok(());
            }
            if let Some(prev_id) = self.lookup_delivered_key(key) {
                self.send_json_to(
                    client_id,
                    &JsonRpcResponse::ok(req_id, json!({"id": prev_id, "status": "sent"})),
                );
                return Ok(());
            }
        }
        let waiting_count = snap
            .entries
            .iter()
            .filter(|e| !self.is_active_msg(&e.id))
            .count();
        if waiting_count >= MAX_QUEUE_LEN {
            self.send_json_to(
                client_id,
                &JsonRpcResponse::err(req_id, ERR_MSG_QUEUE_FULL, QueueError::Full.to_string()),
            );
            return Ok(());
        }

        let queue_empty = waiting_count == 0;
        let not_replacing = self.pending_new_session.is_none();
        let idle = !self.turn_active() && not_replacing;
        let no_write = self.pending_msg_writes.is_empty();
        let live = !self.agent_exited && !self.writer_dead && !self.writer_backpressured;
        let can_direct =
            live && not_replacing && queue_empty && ((idle && no_write) || self.protocol_version >= 2);
        let can_steer = live
            && not_replacing
            && queue_empty
            && !idle
            && self.protocol_version < 2
            && steering_advertised_in(&self.cached_init_result);
        let send_now = can_direct || can_steer;

        let assigned_id =
            resolve_unique_msg_id_with_set(parsed.id.as_deref(), &snap.entries, &self.delivered_ids);
        let entry = QueuedMsg {
            id: assigned_id,
            idempotency_key: parsed.idempotency_key.unwrap_or_else(generate_idempotency_key),
            state: if send_now { MsgState::Sending } else { MsgState::Pending },
            ts_ms: now_ms(),
            text: parsed.text,
            from: parsed.from,
            from_id: parsed.from_id,
            operator: parsed.operator,
            reply: parsed.reply,
            payload: parsed.payload,
        };
        let recipient = self.recipient_label();
        if let Err(e) = validate_prompt_line_size(&entry, &recipient) {
            self.send_json_to(client_id, &JsonRpcResponse::err(req_id, -32602, e.to_string()));
            return Ok(());
        }
        let serialized_len = serde_json::to_string(&entry).map(|s| s.len() + 1).unwrap_or(0);
        if snap.total_bytes.saturating_add(serialized_len) > MAX_QUEUE_BYTES {
            self.send_json_to(
                client_id,
                &JsonRpcResponse::err(req_id, ERR_MSG_QUEUE_FULL, QueueError::FullBytes.to_string()),
            );
            return Ok(());
        }
        if let Err(msg) = check_and_record_rate(&mut self.msg_sent_at) {
            self.send_json_to(client_id, &JsonRpcResponse::err(req_id, ERR_MSG_RATE_LIMIT, msg));
            return Ok(());
        }
        snap.entries.push(entry.clone());
        let pos = waiting_count + 1;
        match lock.write_snapshot(&snap) {
            Ok(stamp) => self.last_queue_stamp = stamp,
            Err(e) => {
                self.send_json_to(client_id, &JsonRpcResponse::err(req_id, -32603, e.to_string()));
                return Ok(());
            }
        }
        drop(lock);

        if send_now {
            match self.dispatch_sending_entry(entry.clone(), can_steer, false) {
                DispatchOutcome::Sent => {
                    self.send_json_to(
                        client_id,
                        &JsonRpcResponse::ok(req_id, json!({"id": entry.id, "status": "sent"})),
                    );
                    return Ok(());
                }
                DispatchOutcome::TooLarge(reason) => {
                    self.send_json_to(client_id, &JsonRpcResponse::err(req_id, -32602, reason));
                    return Ok(());
                }
                DispatchOutcome::Queued => {}
            }
        }
        self.record_and_broadcast_broker_event(json!({
            "type": "msg_queued",
            "id": entry.id,
            "from": entry.from,
            "position": pos
        }));
        let reply = self.queued_reply_json(&entry.id, pos);
        self.send_json_to(client_id, &JsonRpcResponse::ok(req_id, reply));
        self.try_start_next_drain();
        Ok(())
    }

    fn dispatch_sending_entry(&mut self, entry: QueuedMsg, use_steering: bool, queued: bool) -> DispatchOutcome {
        let (agent_id, req_val) = self.build_agent_msg_request(&entry, use_steering, queued);
        let method = if use_steering { "_session/steering" } else { "session/prompt" };
        let (send_val, injected) = self.prepare_agent_forward(method, &req_val);
        let real_len = serde_json::to_string(&send_val).map(|s| s.len() + 1).unwrap_or(usize::MAX);
        if real_len > MAX_AGENT_WRITE_BYTES {
            let reason = "not delivered: too large for this agent's session";
            let key = entry.effective_idempotency_key().to_string();
            self.delivered_keys.insert(key.clone(), entry.id.clone());
            self.delivered_ids.insert(entry.id.clone());
            let masked_text = self.event_log.mask_str(&entry.text);
            let body = format!("{reason} (message: {masked_text})");
            let from_call = !entry.operator && entry.from_id.is_some();
            if let Err(e) = append_msgs_history(
                &self.store_dir,
                &self.broker_id,
                &entry.id,
                entry.ts_ms / 1000,
                from_call,
                entry.from.as_deref(),
                &body,
                Some(&key),
                false,
            ) {
                eprintln!("backmux: warning: failed to append too-large message to .msgs: {e}");
            }
            match remove_queued_msg(&self.store_dir, &self.broker_id, &entry.id) {
                Ok(Some(stamp)) => self.last_queue_stamp = stamp,
                Ok(None) => {}
                Err(e) => {
                    eprintln!("backmux: warning: failed to remove too-large message from queue: {e}")
                }
            }
            eprintln!("backmux: warning: ACP message {} {reason}", entry.id);
            self.record_and_broadcast_broker_event(json!({
                "type": "msg_failed",
                "id": entry.id,
                "from": entry.from,
                "error": reason
            }));
            return DispatchOutcome::TooLarge(reason.to_string());
        }

        let write_id = match self.send_agent_raw(&send_val) {
            Ok(wid) => {
                if injected {
                    self.primer_sent();
                }
                wid
            }
            Err(e) => {
                if matches!(e, AcpError::Closed) {
                    self.mark_writer_dead();
                } else {
                    self.writer_backpressured = true;
                }
                if let Ok(Some(stamp)) = set_queued_msg_state(
                    &self.store_dir,
                    &self.broker_id,
                    &entry.id,
                    MsgState::Pending,
                ) {
                    self.last_queue_stamp = stamp;
                }
                return DispatchOutcome::Queued;
            }
        };
        let rec = match self.event_log.append(EventDir::C2a, req_val.clone()) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("backmux: warning: failed to append message to event log: {e}");
                let mut fallback = req_val;
                mask_json_value(&mut fallback, &|s| self.event_log.mask_str(s));
                EventRecord {
                    seq: self.event_log.last_seq(),
                    ts_ms: now_ms(),
                    dir: EventDir::C2a,
                    msg: fallback,
                }
            }
        };
        let prompt_agent_id = if use_steering { None } else { Some(agent_id) };
        self.prompt_forwarded(None, &rec, prompt_agent_id);
        self.in_flight_msgs.insert(agent_id, entry.clone());
        self.pending_msg_writes.insert(
            write_id,
            PendingMsgWrite { msg_id: entry.id, agent_id, use_steering },
        );
        DispatchOutcome::Sent
    }

    /// Handles writer-thread confirmation. On `ok == true`, clears any writer
    /// backpressure and resumes draining; on `ok == false`, marks `writer_dead`
    /// and reverts unanswered entries ONCE without spinning.
    pub(crate) fn handle_agent_write_done(&mut self, write_id: u64, ok: bool) {
        let pending = self.pending_msg_writes.remove(&write_id);
        if ok {
            let was_bp = std::mem::replace(&mut self.writer_backpressured, false);
            if was_bp || (pending.is_some() && self.pending_msg_writes.is_empty()) {
                self.try_start_next_drain();
            }
            return;
        }
        self.mark_writer_dead();
        let mut revert_ids = Vec::new();
        if let Some(p) = pending {
            if let Some(msg) = self.in_flight_msgs.remove(&p.agent_id) {
                revert_ids.push(msg.id);
                if !p.use_steering {
                    self.cancel_prompt_on_write_failure(p.agent_id);
                }
            }
        }
        for (_, other) in self.pending_msg_writes.drain().collect::<Vec<_>>() {
            if let Some(msg) = self.in_flight_msgs.remove(&other.agent_id) {
                revert_ids.push(msg.id);
                if !other.use_steering {
                    self.cancel_prompt_on_write_failure(other.agent_id);
                }
            }
        }
        if let Ok(Some(stamp)) = reset_msgs_to_pending(&self.store_dir, &self.broker_id, &revert_ids) {
            self.last_queue_stamp = stamp;
        }
    }

    fn cancel_prompt_on_write_failure(&mut self, agent_id: i64) {
        if self.running_prompts.remove(&agent_id) && self.running_prompts.is_empty() && !self.foreground.busy() {
            self.turn_record = None;
            self.record_and_broadcast_broker_event(json!({
                "type": "turn_ended",
                "stopReason": Value::Null,
                "error": "agent stdin closed"
            }));
        }
    }

    fn is_active_msg(&self, msg_id: &str) -> bool {
        self.pending_msg_writes.values().any(|p| p.msg_id == msg_id)
            || self.in_flight_msgs.values().any(|m| m.id == msg_id)
    }

    /// Confirms delivery ONLY when the agent answers this message's own request `id`.
    /// Error answers are recorded as `refused by agent: <error>` and not resent.
    pub(crate) fn confirm_in_flight_msg(&mut self, agent_id: i64, agent_error: Option<&str>) {
        let Some(msg) = self.in_flight_msgs.remove(&agent_id) else {
            return;
        };
        let key = msg.effective_idempotency_key().to_string();
        self.delivered_keys.insert(key.clone(), msg.id.clone());
        self.delivered_ids.insert(msg.id.clone());
        let masked_text = self.event_log.mask_str(&msg.text);
        let body = match agent_error {
            Some(err_msg) => {
                format!("refused by agent: {} (message: {masked_text})", self.event_log.mask_str(err_msg))
            }
            None => masked_text,
        };
        let from_call = !msg.operator && msg.from_id.is_some();
        if let Err(e) = append_msgs_history(
            &self.store_dir,
            &self.broker_id,
            &msg.id,
            msg.ts_ms / 1000,
            from_call,
            msg.from.as_deref(),
            &body,
            Some(&key),
            agent_error.is_none(),
        ) {
            eprintln!("backmux: warning: failed to append to .msgs history: {e}");
        }
        match remove_queued_msg(&self.store_dir, &self.broker_id, &msg.id) {
            Ok(Some(stamp)) => self.last_queue_stamp = stamp,
            Ok(None) => {}
            Err(e) => eprintln!("backmux: warning: failed to remove delivered message from queue: {e}"),
        }
    }

    /// Flips all remaining unanswered in-flight entries back to `Pending` ONCE on exit.
    pub(crate) fn fail_pending_msg_writes_on_exit(&mut self) {
        self.pending_msg_writes.clear();
        let ids: Vec<String> = self.in_flight_msgs.drain().map(|(_, m)| m.id).collect();
        if let Ok(Some(stamp)) = reset_msgs_to_pending(&self.store_dir, &self.broker_id, &ids) {
            self.last_queue_stamp = stamp;
        }
    }

    /// Event-driven drain: when idle, live, and writer healthy, marks the next
    /// waiting entry `sending`, fsyncs, and dispatches it.
    pub(crate) fn try_start_next_drain(&mut self) {
        for _ in 0..=MAX_QUEUE_LEN {
            if self.agent_exited
                || self.writer_dead
                || self.writer_backpressured
                || self.pending_new_session.is_some()
                || self.turn_active()
                || !self.pending_msg_writes.is_empty()
            {
                return;
            }
            let Ok(lock) = QueueLock::exclusive(&self.store_dir, &self.broker_id) else { return };
            let Ok(mut snap) = lock.read_snapshot() else { return };
            warn_malformed_once(
                &mut self.warned_malformed,
                snap.malformed_count,
                &self.store_dir,
                &self.broker_id,
            );
            let Some(idx) = snap.entries.iter().position(|e| !self.is_active_msg(&e.id)) else {
                return;
            };
            snap.entries[idx].state = MsgState::Sending;
            let next = snap.entries[idx].clone();
            match lock.write_snapshot(&snap) {
                Ok(stamp) => self.last_queue_stamp = stamp,
                Err(e) => {
                    eprintln!("backmux: warning: failed to mark queued message sending: {e}");
                    return;
                }
            }
            drop(lock);
            match self.dispatch_sending_entry(next, false, true) {
                DispatchOutcome::TooLarge(_) => continue,
                DispatchOutcome::Sent | DispatchOutcome::Queued => return,
            }
        }
    }
}
