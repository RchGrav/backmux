//! Client-side `_backmux/msg` delivery over `<store>/console/<id>.acp.sock`
//! with CLI-generated IDs/idempotency keys, prompt-size validation, and
//! deduplicated offline queueing when the broker is down or shuts down mid-RPC.

use std::io::{self, BufReader, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::agent_writer::MAX_AGENT_WRITE_BYTES;
use crate::acp::client::AcpError;
use crate::acp::protocol::ERR_MSG_QUEUE_FULL;
use crate::acp::queue::{
    enqueue_msg_offline, generate_idempotency_key, generate_msg_id, QueueError, QueuedMsg,
};
use crate::acp::sock::{broker_socket_path, connect_unix_socket_io};
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

const RPC_TIMEOUT: Duration = Duration::from_secs(10);
const ID_HEX_LEN: usize = 12;
const ALIAS_MAX_LEN: usize = 64;

fn all_lower_hex(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validates a 6-lowercase-hex-character display delivery ID.
pub fn is_valid_msg_id(s: &str) -> bool {
    s.len() == 6 && all_lower_hex(s)
}

/// Validates a 32-lowercase-hex-character (128-bit) idempotency key.
pub fn is_valid_idempotency_key(s: &str) -> bool {
    s.len() == 32 && all_lower_hex(s)
}

/// Exact Rust equivalent of `backmux_valid_id` in `src/core/validate.c`.
pub fn is_valid_id(s: &str) -> bool {
    s.len() == ID_HEX_LEN && all_lower_hex(s)
}

/// Exact Rust equivalent of `backmux_valid_id_prefix` in `src/core/validate.c`.
pub fn is_valid_id_prefix(s: &str) -> bool {
    (1..=ID_HEX_LEN).contains(&s.len()) && all_lower_hex(s)
}

/// Exact Rust equivalent of `backmux_valid_alias` in `src/core/validate.c`.
pub fn is_valid_alias(s: &str) -> bool {
    if s.is_empty() || s.len() > ALIAS_MAX_LEN || s.starts_with('-') || is_valid_id(s) {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Exact Rust equivalent of `backmux_valid_at_machine` in `src/core/validate.c`.
pub fn is_valid_at_machine(s: &str) -> bool {
    let Some((left, right)) = s.split_once('@') else {
        return false;
    };
    if right.contains('@') {
        return false;
    }
    (is_valid_alias(left) || is_valid_id_prefix(left)) && is_valid_alias(right)
}

/// Exact Rust equivalent of the sender claim check in `src/console/broker.c:995`:
/// only a valid ID prefix, valid alias, or `name@machine` is accepted.
pub fn is_valid_sender(s: &str) -> bool {
    is_valid_id_prefix(s) || is_valid_alias(s) || is_valid_at_machine(s)
}

/// Validates an optional sender `from` string; `None` or `""` becomes `Ok(None)`.
pub fn validate_sender_opt(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = raw else {
        return Ok(None);
    };
    if s.is_empty() {
        return Ok(None);
    }
    if !is_valid_sender(s) {
        return Err("invalid sender 'from': must be a valid ID, process name, or name@machine".into());
    }
    Ok(Some(s.to_string()))
}

/// Validates an optional `fromId` string; `None` or `""` becomes `Ok(None)`.
pub fn validate_from_id_opt(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(s) = raw else {
        return Ok(None);
    };
    if s.is_empty() {
        return Ok(None);
    }
    if !is_valid_id_prefix(s) && !is_valid_alias(s) {
        return Err("invalid 'fromId': must be a valid process ID or name".into());
    }
    Ok(Some(s.to_string()))
}

/// Validates that the worst-case wrapped `session/prompt` JSON-RPC line for
/// `entry` fits within `MAX_AGENT_WRITE_BYTES` (4 MiB) for normal session IDs
/// (<= 64 chars) and worst-case 64-char recipient names, so oversized messages
/// are refused immediately at acceptance time.
pub fn validate_prompt_line_size(entry: &QueuedMsg, recipient: &str) -> Result<(), QueueError> {
    let rec = if recipient.len() < ALIAS_MAX_LEN {
        "r".repeat(ALIAS_MAX_LEN)
    } else {
        recipient.to_string()
    };
    let prompt_text = match entry.from.as_deref().filter(|s| !s.is_empty()) {
        Some(sender) if entry.reply => {
            format!(
                "[msg from {sender} to {rec}; reply: backmux msg --as {rec} {sender} \"...\"] {}",
                entry.text
            )
        }
        Some(sender) => format!("[msg from {sender} to {rec}] {}", entry.text),
        None => format!("[msg to {rec}] {}", entry.text),
    };
    let mut meta = json!({
        "id": if entry.id.is_empty() { "000000" } else { &entry.id },
        "from": entry.from,
        "fromId": entry.from_id,
        "operator": entry.operator,
        "reply": entry.reply,
    });
    if let Some(p) = &entry.payload {
        meta["payload"] = p.clone();
    }
    let sample = json!({
        "jsonrpc": "2.0",
        "id": i64::MAX,
        "method": "session/prompt",
        "params": {
            "sessionId": "0".repeat(64),
            "idempotencyKey": "0".repeat(32),
            "prompt": [{"type": "text", "text": prompt_text}],
            "_meta": {"backmux": {"msg": meta}}
        }
    });
    let len = serde_json::to_string(&sample)
        .map(|s| s.len().saturating_add(1))
        .map_err(|e| QueueError::Json(e.to_string()))?;
    if len > MAX_AGENT_WRITE_BYTES {
        return Err(QueueError::TooLarge);
    }
    Ok(())
}

/// Request payload for `send_or_queue_msg`.
#[derive(Debug, Clone)]
pub struct MsgSendRequest {
    pub text: String,
    pub from: Option<String>,
    pub from_id: Option<String>,
    pub operator: bool,
    pub reply: bool,
    pub payload: Option<Value>,
}

/// Result of attempting live `_backmux/msg` RPC or offline durable queueing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MsgSendOutcome {
    Sent { id: String },
    Queued { id: String, position: usize, reason: Option<String> },
    QueuedBrokerDown { id: String, position: usize },
    QueuedBrokerTimeout { id: String, position: usize },
    QueueFull(String),
    /// A message was submitted but the broker returned no usable receipt.
    Unconfirmed,
}

fn is_timeout_io(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

fn is_broker_gone_io(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
    ) || is_timeout_io(e)
}

fn fallback_offline(
    store_dir: &Path,
    broker_id: &str,
    entry: QueuedMsg,
    timed_out: bool,
) -> Result<MsgSendOutcome, AcpError> {
    match enqueue_msg_offline(store_dir, broker_id, entry) {
        Ok((saved, position)) => {
            if timed_out {
                Ok(MsgSendOutcome::QueuedBrokerTimeout { id: saved.id, position })
            } else {
                Ok(MsgSendOutcome::QueuedBrokerDown { id: saved.id, position })
            }
        }
        Err(QueueError::AlreadyDelivered(id)) => Ok(MsgSendOutcome::Sent { id }),
        Err(QueueError::Full) => Ok(MsgSendOutcome::QueueFull(QueueError::Full.to_string())),
        Err(QueueError::FullBytes) => {
            Ok(MsgSendOutcome::QueueFull(QueueError::FullBytes.to_string()))
        }
        Err(QueueError::TooLarge) => Err(AcpError::Protocol(QueueError::TooLarge.to_string())),
        Err(QueueError::RateLimit) => Err(AcpError::Protocol(QueueError::RateLimit.to_string())),
        Err(QueueError::Io(s)) => Err(AcpError::Io(s)),
        Err(QueueError::Json(s)) => Err(AcpError::Json(s)),
    }
}

/// Sends `_backmux/msg` to a running ACP broker over `<store>/console/<id>.acp.sock`,
/// or enqueues into the durable on-disk queue when the broker is not running or
/// disconnects mid-RPC, reusing the same CLI-generated `id` and `idempotencyKey`.
pub fn send_or_queue_msg(
    store_dir: &Path,
    broker_id: &str,
    req: &MsgSendRequest,
) -> Result<MsgSendOutcome, AcpError> {
    send_or_queue_msg_with_timeout(store_dir, broker_id, req, RPC_TIMEOUT)
}

pub(crate) fn send_or_queue_msg_with_timeout(
    store_dir: &Path,
    broker_id: &str,
    req: &MsgSendRequest,
    rpc_timeout: Duration,
) -> Result<MsgSendOutcome, AcpError> {
    if req.text.is_empty() {
        return Err(AcpError::Protocol("message text must not be empty".to_string()));
    }
    let from = validate_sender_opt(req.from.as_deref()).map_err(AcpError::Protocol)?;
    let from_id = validate_from_id_opt(req.from_id.as_deref()).map_err(AcpError::Protocol)?;
    if let Some(p) = &req.payload {
        if !p.is_null() && !p.is_object() {
            return Err(AcpError::Protocol("payload must be a JSON object".to_string()));
        }
    }
    let mut entry = QueuedMsg::new(
        req.text.clone(),
        from.clone(),
        from_id.clone(),
        req.operator,
        req.reply,
        req.payload.clone(),
    );
    entry.id = generate_msg_id(&[]);
    entry.idempotency_key = generate_idempotency_key();
    validate_prompt_line_size(&entry, broker_id).map_err(|e| AcpError::Protocol(e.to_string()))?;

    let sock_path = broker_socket_path(store_dir, broker_id)?;
    let mut stream = match connect_unix_socket_io(&sock_path) {
        Ok(s) => s,
        Err(e) if is_broker_gone_io(&e) => {
            return fallback_offline(store_dir, broker_id, entry, is_timeout_io(&e))
        }
        Err(e) => return Err(AcpError::Io(format!("{}: {e}", sock_path.display()))),
    };

    let _ = stream.set_read_timeout(Some(rpc_timeout));
    let _ = stream.set_write_timeout(Some(rpc_timeout));
    let mut params = json!({
        "id": entry.id,
        "idempotencyKey": entry.idempotency_key,
        "text": entry.text,
        "operator": entry.operator,
        "reply": entry.reply,
    });
    if let Some(f) = &from {
        params["from"] = json!(f);
    }
    if let Some(fid) = &from_id {
        params["fromId"] = json!(fid);
    }
    if let Some(p) = &entry.payload {
        params["payload"] = p.clone();
    }
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "_backmux/msg", "params": params});
    let line = serde_json::to_string(&rpc).map_err(|e| AcpError::Json(e.to_string()))?;
    if let Err(e) = stream
        .write_all(line.as_bytes())
        .and_then(|_| stream.write_all(b"\n"))
        .and_then(|_| stream.flush())
    {
        if is_broker_gone_io(&e) {
            return fallback_offline(store_dir, broker_id, entry, is_timeout_io(&e));
        }
        return Err(AcpError::Io(format!("write to broker socket: {e}")));
    }

    let mut reader = BufReader::new(stream);
    let resp_line = match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES) {
        Ok(BoundedLine::Line(s)) => s,
        Ok(BoundedLine::Eof) => return fallback_offline(store_dir, broker_id, entry, false),
        Ok(BoundedLine::Oversized | BoundedLine::InvalidUtf8) => {
            return Ok(MsgSendOutcome::Unconfirmed)
        }
        Err(e) if is_broker_gone_io(&e) => {
            return fallback_offline(store_dir, broker_id, entry, is_timeout_io(&e))
        }
        Err(e) => return Err(AcpError::Io(format!("read from broker socket: {e}"))),
    };
    decode_receipt(&resp_line)
}

fn decode_receipt(line: &str) -> Result<MsgSendOutcome, AcpError> {
    let Ok(val) = serde_json::from_str::<Value>(line) else {
        return Ok(MsgSendOutcome::Unconfirmed);
    };
    if val["id"] != 1 || val["jsonrpc"] != "2.0" || (!val["error"].is_null() && !val["result"].is_null()) {
        return Ok(MsgSendOutcome::Unconfirmed);
    }
    if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(-32603);
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("broker error")
            .to_string();
        if code == ERR_MSG_QUEUE_FULL {
            return Ok(MsgSendOutcome::QueueFull(msg));
        }
        return Err(AcpError::Rpc { code, message: msg });
    }
    let res = &val["result"];
    let Some(id) = res["id"].as_str().filter(|s| is_valid_msg_id(s)).map(str::to_owned) else {
        return Ok(MsgSendOutcome::Unconfirmed);
    };
    if res["status"] == "queued" {
        let Some(pos) = res["position"].as_u64().and_then(|n| usize::try_from(n).ok()).filter(|&n| n > 0) else {
            return Ok(MsgSendOutcome::Unconfirmed);
        };
        let reason = res
            .get("reason")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(MsgSendOutcome::Queued { id, position: pos, reason })
    } else if res["status"] == "sent" {
        Ok(MsgSendOutcome::Sent { id })
    } else {
        Ok(MsgSendOutcome::Unconfirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_or_unrelated_replies_cannot_confirm_delivery() {
        let valid = json!({"jsonrpc":"2.0","id":1,"result":{"status":"sent","id":"0a1b2c"}});
        assert!(matches!(decode_receipt(&valid.to_string()), Ok(MsgSendOutcome::Sent { .. })));
        for (key, value) in [
            ("/result/id", json!("invalid")),
            ("/result/status", json!("queued")),
            ("/result/status", json!("unknown")),
            ("/result", json!({})),
            ("/id", json!(2)),
        ] {
            let mut reply = valid.clone();
            *reply.pointer_mut(key).unwrap() = value;
            assert_eq!(decode_receipt(&reply.to_string()).unwrap(), MsgSendOutcome::Unconfirmed);
        }
        assert_eq!(decode_receipt("{").unwrap(), MsgSendOutcome::Unconfirmed);
    }
}
