//! Safe JSON-RPC replay, observer allow-list, and `_backmux/event` / `_meta.backmux`
//! formatting helpers for the ACP broker server.

use serde_json::{json, Value};

use crate::acp::event_log::{EventDir, EventRecord};

/// Strict allow-list of JSON-RPC methods that a read-only observer may invoke.
/// Every other method (including `session/prompt`, `session/cancel`,
/// `session/fork`, etc.) is rejected with `-31001`.
pub(crate) fn is_observer_allowed_method(method: &str) -> bool {
    matches!(
        method,
        "initialize" | "session/resume" | "session/load" | "_backmux/take_control"
    )
}

pub(crate) fn extract_backmux_role(params: Option<&Value>) -> Option<&str> {
    params?
        .get("_meta")?
        .get("backmux")?
        .get("role")?
        .as_str()
}

pub(crate) fn extract_replay_from(params: Option<&Value>) -> u64 {
    let Some(p) = params else {
        return 0;
    };
    p.get("replayFrom")
        .and_then(Value::as_u64)
        .or_else(|| {
            p.get("_meta")
                .and_then(|m| m.get("backmux"))
                .and_then(|b| b.get("replayFrom").or_else(|| b.get("replay_from")))
                .and_then(Value::as_u64)
        })
        .unwrap_or(0)
}

pub(crate) fn attach_backmux_meta(notif: &mut Value, backmux: Value) {
    let Some(params) = notif.get_mut("params").and_then(Value::as_object_mut) else {
        return;
    };
    let meta = params.entry("_meta".to_string()).or_insert_with(|| json!({}));
    if let Some(meta_obj) = meta.as_object_mut() {
        meta_obj.insert("backmux".to_string(), backmux);
    }
}

pub(crate) fn set_result_backmux_meta(result: &mut Value, backmux: Value) {
    if let Some(obj) = result.as_object_mut() {
        let meta = obj.entry("_meta".to_string()).or_insert_with(|| json!({}));
        if let Some(meta_obj) = meta.as_object_mut() {
            meta_obj.insert("backmux".to_string(), backmux);
        }
    }
}

/// Formats a broker event as a `_backmux/event` JSON-RPC extension notification
/// (never inventing custom `sessionUpdate` kinds).
pub(crate) fn broker_event_notification(rec: &EventRecord, session_id: &str, replayed: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "_backmux/event",
        "params": {
            "sessionId": session_id,
            "seq": rec.seq,
            "ts_ms": rec.ts_ms,
            "replayed": replayed,
            "event": rec.msg,
            "_meta": {
                "backmux": {
                    "seq": rec.seq,
                    "ts_ms": rec.ts_ms,
                    "replayed": replayed,
                    "event": rec.msg
                }
            }
        }
    })
}

/// Returns the replay-complete notification(s): always `_backmux/event`, plus
/// v2's standard `session/update` (`sessionUpdate: "replay_complete"`) when
/// `protocol_version >= 2` (per `docs/acp-interface.md` section 4.6).
pub(crate) fn replay_complete_notifications(
    session_id: &str,
    last_seq: u64,
    protocol_version: u32,
) -> Vec<Value> {
    let mut out = Vec::with_capacity(2);
    if protocol_version >= 2 {
        out.push(json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "replay_complete"
                },
                "_meta": {
                    "backmux": {
                        "replay_complete": true,
                        "last_seq": last_seq
                    }
                }
            }
        }));
    }
    out.push(json!({
        "jsonrpc": "2.0",
        "method": "_backmux/event",
        "params": {
            "sessionId": session_id,
            "event": {
                "type": "replay_complete",
                "last_seq": last_seq
            },
            "_meta": {
                "backmux": {
                    "replay_complete": true,
                    "last_seq": last_seq
                }
            }
        }
    }));
    out
}

/// The text a prompt's content block shows as in a `user_message_chunk`: a
/// text block's text, or a short placeholder for other content.
fn prompt_block_text(block: &Value) -> String {
    let kind = block.get("type").and_then(Value::as_str).unwrap_or("content");
    let uri = |v: Option<&Value>| v.and_then(|v| v.get("uri")).and_then(Value::as_str).map(str::to_string);
    match kind {
        "text" => block.get("text").and_then(Value::as_str).unwrap_or_default().to_string(),
        "resource_link" => format!("[resource: {}]", uri(Some(block)).unwrap_or_default()),
        "resource" => format!("[resource: {}]", uri(block.get("resource")).unwrap_or_default()),
        other => format!("[{other}]"),
    }
}

/// The `user_message_chunk` updates, one per content block, that show the
/// logged `session/prompt` request `rec` to other clients.
pub(crate) fn prompt_chunk_notifications(rec: &EventRecord, session_id: &str, replayed: bool) -> Vec<Value> {
    let blocks = rec.msg.get("params").and_then(|p| p.get("prompt")).and_then(Value::as_array);
    let msg_meta = rec
        .msg
        .get("params")
        .and_then(|p| p.get("_meta"))
        .and_then(|m| m.get("backmux"))
        .and_then(|b| b.get("msg"));
    blocks
        .into_iter()
        .flatten()
        .map(|block| {
            let mut bm = json!({"seq": rec.seq, "ts_ms": rec.ts_ms, "replayed": replayed});
            if let Some(m) = msg_meta {
                bm["msg"] = m.clone();
            }
            json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": session_id,
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "content": {"type": "text", "text": prompt_block_text(block)}
                    },
                    "_meta": {"backmux": bm}
                }
            })
        })
        .collect()
}

/// True for the broker events that describe the current turn. They are
/// logged but not replayed: a joining client is sent the current state
/// after the replay instead.
fn is_turn_event(msg: &Value) -> bool {
    matches!(msg.get("type").and_then(Value::as_str), Some("turn_started" | "turn_ended"))
}

/// Converts a stored `EventRecord` into the notifications a replay sends.
/// Responses and requests are not replayed, except that a `session/prompt`
/// request is shown as `user_message_chunk` updates.
pub(crate) fn replay_notifications_for(rec: &EventRecord, session_id: &str) -> Vec<Value> {
    match rec.dir {
        EventDir::A2c => {
            if rec.msg.get("id").is_some() {
                return Vec::new();
            }
            if rec.msg.get("method").and_then(Value::as_str) != Some("session/update") {
                return Vec::new();
            }
            // Notices are transient. A join sends one current state and
            // replay marker independently of the stored history.
            if matches!(rec.msg["params"]["update"]["sessionUpdate"].as_str(),
                Some("state_update" | "notice" | "replay_complete")) {
                return Vec::new();
            }
            let mut notif = rec.msg.clone();
            attach_backmux_meta(
                &mut notif,
                json!({
                    "seq": rec.seq,
                    "ts_ms": rec.ts_ms,
                    "replayed": true
                }),
            );
            vec![notif]
        }
        EventDir::Broker if is_turn_event(&rec.msg) => Vec::new(),
        EventDir::Broker => vec![broker_event_notification(rec, session_id, true)],
        EventDir::C2a
            if matches!(
                rec.msg.get("method").and_then(Value::as_str),
                Some("session/prompt" | "_session/steering")
            ) =>
        {
            prompt_chunk_notifications(rec, session_id, true)
        }
        EventDir::C2a => Vec::new(),
    }
}
