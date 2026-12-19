//! Phase-1 (pre-`initialize`) client request handling and shared `_backmux/msg`
//! parameter parsing, monotonic rate limiting, and malformed-line reporting.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::msg_client::{
    is_valid_idempotency_key, is_valid_msg_id, validate_from_id_opt, validate_prompt_line_size,
    validate_sender_opt,
};
use crate::acp::msgs_log::resolve_unique_msg_id_with_set;
use crate::acp::protocol::{JsonRpcId, JsonRpcResponse, ERR_MSG_QUEUE_FULL, ERR_MSG_RATE_LIMIT};
use crate::acp::queue::{
    find_duplicate_key_pos, generate_idempotency_key, now_ms, queue_path, record_dir_for_store,
    MsgState, QueueError, QueueLock, QueuedMsg, BROKER_MSG_RATE, MAX_QUEUE_BYTES, MAX_QUEUE_LEN,
};
use crate::acp::server_client::{ClientId, ClientWriter};

const BROKER_MSG_WINDOW: Duration = Duration::from_secs(60);
/// Cap on buffered pre-initialize non-`_backmux` client requests (1 MiB).
pub const MAX_PRE_INIT_DEFERRED_BYTES: usize = 1024 * 1024;

pub(crate) struct ParsedMsg {
    pub id: Option<String>,
    pub idempotency_key: Option<String>,
    pub text: String,
    pub from: Option<String>,
    pub from_id: Option<String>,
    pub operator: bool,
    pub reply: bool,
    pub payload: Option<Value>,
}

pub(crate) fn parse_msg_params(params: Option<&Value>) -> Result<ParsedMsg, String> {
    let Some(p) = params.and_then(Value::as_object) else {
        return Err("invalid params: expected object".into());
    };
    let Some(text) = p.get("text").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err("invalid params: non-empty 'text' required".into());
    };
    let id = match p.get("id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_valid_msg_id(s) => Some(s.clone()),
        Some(_) => return Err("invalid params: 'id' must be 6 lowercase hex characters".into()),
    };
    let idempotency_key = match p.get("idempotencyKey") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_valid_idempotency_key(s) => Some(s.clone()),
        Some(_) => {
            return Err(
                "invalid params: 'idempotencyKey' must be 32 lowercase hex characters".into(),
            )
        }
    };
    let from_raw = match p.get("from") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err("invalid params: 'from' must be a string".into()),
    };
    let from = validate_sender_opt(from_raw)?;
    let from_id_raw = match p.get("fromId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return Err("invalid params: 'fromId' must be a string".into()),
    };
    let from_id = validate_from_id_opt(from_id_raw)?;
    let payload = match p.get("payload") {
        None | Some(Value::Null) => None,
        Some(v) if v.is_object() => Some(v.clone()),
        Some(_) => return Err("invalid params: 'payload' must be a JSON object".into()),
    };
    let operator = p.get("operator").and_then(Value::as_bool).unwrap_or(false);
    let reply = p.get("reply").and_then(Value::as_bool).unwrap_or(true);
    Ok(ParsedMsg {
        id,
        idempotency_key,
        text: text.to_string(),
        from,
        from_id,
        operator,
        reply,
        payload,
    })
}

pub(crate) fn check_and_record_rate(sent_at: &mut VecDeque<Instant>) -> Result<(), String> {
    let now = Instant::now();
    while sent_at
        .front()
        .is_some_and(|&t| now.saturating_duration_since(t) >= BROKER_MSG_WINDOW)
    {
        sent_at.pop_front();
    }
    if sent_at.len() >= BROKER_MSG_RATE {
        return Err(format!("rate limit: {BROKER_MSG_RATE} messages a minute to one process"));
    }
    sent_at.push_back(now);
    Ok(())
}

/// Logs malformed `.acp.queue` line count at most once without quoting contents.
pub(crate) fn warn_malformed_once(
    warned: &mut bool,
    malformed_count: usize,
    store_dir: &Path,
    broker_id: &str,
) {
    if malformed_count > 0 && !*warned {
        *warned = true;
        let p = queue_path(store_dir, broker_id)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| format!("{broker_id}.acp.queue"));
        eprintln!("backmux: warning: preserving {malformed_count} malformed line(s) in {p}");
    }
}

pub(crate) fn recipient_label_in(store_dir: &Path, broker_id: &str) -> String {
    let rec_path = record_dir_for_store(store_dir).join(format!("{broker_id}.json"));
    if let Ok(raw) = fs::read_to_string(&rec_path) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            if let Some(name) = v.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                return name.to_string();
            }
        }
    }
    broker_id.to_string()
}

fn push_writer_json(
    clients: &mut HashMap<ClientId, ClientWriter>,
    cid: ClientId,
    resp: &JsonRpcResponse,
) {
    if let Ok(line) = serde_json::to_string(resp) {
        if let Some(w) = clients.get(&cid) {
            let _ = w.try_push(line);
        }
    }
}

fn reply_ok(clients: &mut HashMap<ClientId, ClientWriter>, cid: ClientId, id: JsonRpcId, v: Value) {
    push_writer_json(clients, cid, &JsonRpcResponse::ok(id, v));
}

fn reply_err(
    clients: &mut HashMap<ClientId, ClientWriter>,
    cid: ClientId,
    id: JsonRpcId,
    code: i64,
    msg: impl Into<String>,
) {
    push_writer_json(clients, cid, &JsonRpcResponse::err(id, code, msg.into()));
}

/// Mutable state tracked during Phase 1 (before agent `initialize` completes).
pub(crate) struct PreInitState {
    pub mcp: super::server::mcp::Observations,
    pub clients: HashMap<ClientId, ClientWriter>,
    pub registered: HashSet<ClientId>,
    pub owner_client_id: Option<ClientId>,
    pub owner_claimed: bool,
    pub shutdown_requested: bool,
    pub deferred: Vec<(ClientId, String)>,
    pub deferred_bytes: usize,
    pub msg_sent_at: VecDeque<Instant>,
    pub warned_malformed: bool,
    pub warned_deferred_full: bool,
    pub delivered_keys: HashMap<String, String>,
    pub delivered_ids: HashSet<String>,
}

impl PreInitState {
    pub fn new(
        delivered_keys: HashMap<String, String>,
        delivered_ids: HashSet<String>,
    ) -> Self {
        Self {
            mcp: Default::default(),
            clients: HashMap::new(),
            registered: HashSet::new(),
            owner_client_id: None,
            owner_claimed: false,
            shutdown_requested: false,
            deferred: Vec::new(),
            deferred_bytes: 0,
            msg_sent_at: VecDeque::new(),
            warned_malformed: false,
            warned_deferred_full: false,
            delivered_keys,
            delivered_ids,
        }
    }

    pub fn remove_client(&mut self, cid: ClientId) {
        if let Some(w) = self.clients.remove(&cid) {
            w.abort();
        }
        self.registered.remove(&cid);
        self.mcp.remove(cid);
        if self.owner_client_id == Some(cid) {
            self.owner_client_id = None;
            if self.registered.is_empty() {
                self.shutdown_requested = true;
            }
        }
        let mut kept = Vec::with_capacity(self.deferred.len());
        let mut bytes = 0usize;
        for (id, line) in self.deferred.drain(..) {
            if id != cid {
                bytes = bytes.saturating_add(line.len());
                kept.push((id, line));
            }
        }
        self.deferred = kept;
        self.deferred_bytes = bytes;
    }

    /// Notifies every connected pre-init client of a startup/handshake error
    /// before the broker closes its sockets: answers deferred requests that
    /// carry a JSON-RPC `id` with an error response, and sends a
    /// `_backmux/event` (`startup_error`) to clients without a deferred request.
    pub fn fail_startup(&mut self, err: &AcpError) {
        let (code, message) = err.startup_error();
        let mut notified = HashSet::new();
        for (cid, line) in self.deferred.drain(..) {
            let id = serde_json::from_str::<Value>(line.trim())
                .ok()
                .and_then(|v| v.get("id").cloned())
                .and_then(|v| serde_json::from_value::<JsonRpcId>(v).ok());
            if let Some(req_id) = id {
                push_writer_json(
                    &mut self.clients,
                    cid,
                    &JsonRpcResponse::err(req_id, code, message.clone()),
                );
                notified.insert(cid);
            }
        }
        self.deferred_bytes = 0;
        let event_line = json!({
            "jsonrpc": "2.0",
            "method": "_backmux/event",
            "params": {
                "event": {
                    "type": "startup_error",
                    "code": code,
                    "message": message,
                }
            }
        })
        .to_string();
        for (&cid, writer) in &self.clients {
            if !notified.contains(&cid) {
                let _ = writer.try_push(event_line.clone());
            }
        }
    }
}

/// Handles client lines arriving BEFORE the agent `initialize` handshake completes.
/// `_backmux/ping` and `_backmux/msg` are answered immediately (queueing messages
/// durably); other requests are buffered up to `MAX_PRE_INIT_DEFERRED_BYTES`.
pub(crate) fn handle_pre_init_client_line(
    store_dir: &Path,
    broker_id: &str,
    pre: &mut PreInitState,
    client_id: ClientId,
    line: String,
) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    let val: Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => {
            buffer_deferred(pre, client_id, line, None);
            return;
        }
    };
    let method = val.get("method").and_then(Value::as_str).unwrap_or("");
    let id: Option<JsonRpcId> = val.get("id").and_then(|v| serde_json::from_value(v.clone()).ok());
    if let Some(result) = pre.mcp.handle(client_id, method, None) {
        if let Some(id) = id {
            reply_ok(&mut pre.clients, client_id, id, result);
        }
        return;
    }
    match method {
        "_backmux/ping" => {
            if let Some(req_id) = id {
                push_writer_json(&mut pre.clients, client_id, &JsonRpcResponse::ok(req_id, json!({})));
            }
            return;
        }
        "_backmux/clients" => {
            if let Some(req_id) = id {
                let n = pre.registered.len();
                push_writer_json(
                    &mut pre.clients,
                    client_id,
                    &JsonRpcResponse::ok(req_id, json!({"clients": n, "joined": 0})),
                );
            }
            return;
        }
        "_backmux/shutdown_if_sole" => {
            let others = pre.registered.iter().filter(|&&c| c != client_id).count();
            let shutdown = others == 0;
            if shutdown {
                pre.shutdown_requested = true;
            }
            if let Some(req_id) = id {
                push_writer_json(
                    &mut pre.clients,
                    client_id,
                    &JsonRpcResponse::ok(req_id, json!({"shutdown": shutdown, "otherClients": others})),
                );
            }
            return;
        }
        m if m.starts_with("_backmux/")
            && !matches!(m, "_backmux/msg" | "_backmux/take_control" | "_backmux/set_policy") =>
        {
            if let Some(req_id) = id {
                push_writer_json(
                    &mut pre.clients,
                    client_id,
                    &JsonRpcResponse::err(req_id, -32601, "method not found"),
                );
            }
            return;
        }
        "_backmux/msg" => {}
        _ => {
            pre.registered.insert(client_id);
            if !pre.owner_claimed
                && matches!(method, "initialize" | "session/resume" | "session/load" | "session/new")
                && val.pointer("/params/_meta/backmux/owner").and_then(Value::as_bool) == Some(true)
            {
                pre.owner_client_id = Some(client_id);
                pre.owner_claimed = true;
            }
            buffer_deferred(pre, client_id, line, id);
            return;
        }
    }
    let req_id = id.unwrap_or(JsonRpcId::Null);
    let parsed = match parse_msg_params(val.get("params")) {
        Ok(p) => p,
        Err(msg) => return reply_err(&mut pre.clients, client_id, req_id, -32602, msg),
    };
    let lock = match QueueLock::exclusive(store_dir, broker_id) {
        Ok(l) => l,
        Err(e) => return reply_err(&mut pre.clients, client_id, req_id, -32603, e.to_string()),
    };
    let mut snap = match lock.read_snapshot() {
        Ok(s) => s,
        Err(e) => return reply_err(&mut pre.clients, client_id, req_id, -32603, e.to_string()),
    };
    warn_malformed_once(&mut pre.warned_malformed, snap.malformed_count, store_dir, broker_id);
    if let Some(key) = parsed.idempotency_key.as_deref() {
        if let Some(i) = find_duplicate_key_pos(&snap.entries, key) {
            let dup = &snap.entries[i];
            return reply_ok(&mut pre.clients, client_id, req_id, json!({"id": dup.id, "status": "queued", "position": i + 1}));
        }
        if let Some(prev_id) = pre.delivered_keys.get(key).or_else(|| {
            find_duplicate_key_pos(&snap.receipts, key).map(|i| &snap.receipts[i].id)
        }) {
            return reply_ok(&mut pre.clients, client_id, req_id, json!({"id": prev_id, "status": "sent"}));
        }
    }
    if snap.entries.len() >= MAX_QUEUE_LEN {
        return reply_err(&mut pre.clients, client_id, req_id, ERR_MSG_QUEUE_FULL, QueueError::Full.to_string());
    }
    let entry = QueuedMsg {
        id: match resolve_unique_msg_id_with_set(parsed.id.as_deref(), &snap, &pre.delivered_ids) {
            Some(id) => id,
            None => return reply_err(&mut pre.clients, client_id, req_id, -32603, "no message IDs available"),
        },
        idempotency_key: parsed.idempotency_key.unwrap_or_else(generate_idempotency_key),
        state: MsgState::Pending,
        ts_ms: now_ms(),
        text: parsed.text,
        from: parsed.from,
        from_id: parsed.from_id,
        operator: parsed.operator,
        reply: parsed.reply,
        payload: parsed.payload,
    };
    let recipient = recipient_label_in(store_dir, broker_id);
    if let Err(e) = validate_prompt_line_size(&entry, &recipient) {
        return reply_err(&mut pre.clients, client_id, req_id, -32602, e.to_string());
    }
    let serialized_len = serde_json::to_string(&entry).map(|s| s.len() + 1).unwrap_or(0);
    if snap.total_bytes.saturating_add(serialized_len) > MAX_QUEUE_BYTES {
        return reply_err(&mut pre.clients, client_id, req_id, ERR_MSG_QUEUE_FULL, QueueError::FullBytes.to_string());
    }
    if let Err(msg) = check_and_record_rate(&mut pre.msg_sent_at) {
        return reply_err(&mut pre.clients, client_id, req_id, ERR_MSG_RATE_LIMIT, msg);
    }
    snap.entries.push(entry.clone());
    let pos = snap.entries.len();
    if let Err(e) = lock.write_snapshot(&snap) {
        return reply_err(&mut pre.clients, client_id, req_id, -32603, e.to_string());
    }
    reply_ok(&mut pre.clients, client_id, req_id, json!({"id": entry.id, "status": "queued", "position": pos}));
}

fn buffer_deferred(
    pre: &mut PreInitState,
    client_id: ClientId,
    line: String,
    req_id: Option<JsonRpcId>,
) {
    if pre.deferred_bytes.saturating_add(line.len()) > MAX_PRE_INIT_DEFERRED_BYTES {
        if !pre.warned_deferred_full {
            pre.warned_deferred_full = true;
            eprintln!(
                "backmux: warning: pre-initialization request buffer full; dropping excess requests"
            );
        }
        if let Some(id) = req_id {
            push_writer_json(
                &mut pre.clients,
                client_id,
                &JsonRpcResponse::err(
                    id,
                    -32603,
                    "broker starting up: pre-initialization request buffer full",
                ),
            );
        }
        return;
    }
    pre.deferred_bytes = pre.deferred_bytes.saturating_add(line.len());
    pre.deferred.push((client_id, line));
}

pub(crate) fn mask_json_value(val: &mut Value, mask: &impl Fn(&str) -> String) {
    match val {
        Value::String(s) => *s = mask(s),
        Value::Array(arr) => {
            for v in arr {
                mask_json_value(v, mask);
            }
        }
        Value::Object(map) => {
            for v in map.values_mut() {
                mask_json_value(v, mask);
            }
        }
        _ => {}
    }
}

pub(crate) fn format_msg_prompt_text(
    entry: &QueuedMsg,
    recipient: &str,
    message_tool: bool,
    route: &str,
) -> String {
    let sender = entry.from.as_deref().filter(|s| !s.is_empty());
    let from = sender.map(|s| format!(" from {s}")).unwrap_or_default();
    let reply = match sender {
        Some(s) if entry.reply && message_tool => format!("; reply with the backmux_msg tool to {s}"),
        Some(s) if entry.reply => format!("; reply: backmux msg {s} \"...\""),
        _ => String::new(),
    };
    let id = if entry.id.is_empty() { "000000" } else { &entry.id };
    format!("[msg{from} to {recipient}; {id} {route}{reply}] {}", entry.text)
}

pub(crate) fn steering_advertised_in(init_result: &Value) -> bool {
    crate::acp::protocol::steering_extension(&init_result["_meta"], &init_result["agentCapabilities"])
}
