//! Safe JSON-RPC replay and `_meta.backmux` helpers for the ACP broker server.

use serde_json::{json, Value};

use crate::acp::event_log::{EventDir, EventRecord};

pub(crate) fn is_mutating_method(method: &str) -> bool {
    matches!(
        method,
        "session/prompt"
            | "session/cancel"
            | "_session/steering"
            | "session/set_mode"
            | "session/set_config_option"
            | "session/set_model"
            | "session/close"
    ) || method.starts_with("session/set_")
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

pub(crate) fn broker_event_notification(rec: &EventRecord, session_id: &str, replayed: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "broker_event",
                "event": rec.msg
            },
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

pub(crate) fn replay_complete_notification(session_id: &str, last_seq: u64) -> Value {
    json!({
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
    })
}

/// Converts a stored `EventRecord` into a safe replay notification, returning
/// `None` for raw JSON-RPC responses and requests (which are never replayed).
pub(crate) fn replay_notification_for(rec: &EventRecord, session_id: &str) -> Option<Value> {
    match rec.dir {
        EventDir::A2c => {
            if rec.msg.get("id").is_some() {
                return None;
            }
            if rec.msg.get("method").and_then(Value::as_str) != Some("session/update") {
                return None;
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
            Some(notif)
        }
        EventDir::Broker => Some(broker_event_notification(rec, session_id, true)),
        EventDir::C2a => None,
    }
}
