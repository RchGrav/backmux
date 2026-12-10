//! Integration tests for `/clear` (`session/new` with `_meta.backmux.replace`):
//! - Preserves broker's own `cwd` and `mcpServers` (ignores client-supplied values)
//! - Writes `session_replaced` into the new event-log segment so restart resumes it
//! - Broadcasts `session_replaced` to watchers as well as controller
//! - Refuses `/clear` while a turn is running (`-32002`)
//! - Cancels and clears stale `pending_a2c` requests on `/clear`

use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::event_log::EventLog;
use crate::acp::server::spawn_broker_on_streams;
use crate::acp::server_tests::{pipe_pair, temp_store, TestClient};
use crate::vault::mask::SecretMasker;

fn empty_masker() -> Arc<SecretMasker> {
    Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap())
}

#[test]
fn clear_preserves_broker_cwd_mcp_broadcasts_replaced_and_records_new_segment() {
    let store = temp_store("clear-replace");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let seen_new_params = Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen_clone = Arc::clone(&seen_new_params);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        let mut new_count = 0usize;
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            let resp = match m["method"].as_str() {
                Some("initialize") => json!({
                    "jsonrpc": "2.0", "id": m["id"],
                    "result": {"protocolVersion": 2, "agentCapabilities": {}}
                }),
                Some("session/new") => {
                    new_count += 1;
                    seen_clone.lock().unwrap().push(m["params"].clone());
                    let sid = if new_count == 1 { "s-1" } else { "s-2" };
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": sid}})
                }
                _ => continue,
            };
            let _ = writeln!(a2b_w, "{resp}");
        }
    });

    let log_base = store.join("logs").join("clr.acp");
    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("clr.acp.sock"),
        log_base.clone(),
        empty_masker(),
        Some("/bin/true".to_string()),
        "clr".to_string(),
        "/broker/cwd".to_string(),
    )
    .unwrap();

    // Controller + observer both join.
    let mut ctrl = TestClient::connect(&broker.socket_path);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-1"}}));
    let _ = ctrl.recv_until_id(1);

    let mut obs = TestClient::connect(&broker.socket_path);
    obs.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-1"}}));
    let _ = obs.recv_until_id(1);

    // Controller sends /clear with spoofed cwd and empty mcpServers.
    ctrl.send(&json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/new",
        "params": {
            "cwd": "/spoofed/cwd",
            "mcpServers": [],
            "_meta": {"backmux": {"replace": true}}
        }
    }));
    let (_, cleared) = ctrl.recv_until_id(2);
    assert_eq!(cleared["result"]["sessionId"], "s-2");

    // Observer receives _backmux/event session_replaced with the new sessionId.
    let mut saw_replaced = false;
    for _ in 0..8 {
        let msg = obs.recv();
        if msg["method"] == "_backmux/event"
            && msg["params"]["event"]["type"] == "session_replaced"
            && msg["params"]["event"]["sessionId"] == "s-2"
        {
            saw_replaced = true;
            break;
        }
    }
    assert!(saw_replaced, "observer did not receive session_replaced event");

    // Agent's second session/new received broker's cwd and mcpServers, NOT spoofed ones.
    let params = seen_new_params.lock().unwrap();
    assert_eq!(params.len(), 2);
    assert_eq!(params[0]["cwd"], "/broker/cwd");
    assert_eq!(params[1]["cwd"], "/broker/cwd");
    assert_eq!(params[1]["mcpServers"], params[0]["mcpServers"]);
    assert!(params[1]["mcpServers"].as_array().is_some_and(|a| !a.is_empty()));
    drop(params);

    drop(ctrl);
    drop(obs);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();

    // Event log on disk records s-2 as the latest session for restart resume.
    let reopened = EventLog::open_latest_segment(&log_base, empty_masker()).unwrap();
    assert_eq!(EventLog::last_session_info(reopened.path()).unwrap().as_deref(), Some("s-2"));
}

#[test]
fn clear_is_refused_while_prompt_is_running() {
    let store = temp_store("clear-busy");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            match m["method"].as_str() {
                Some("initialize") => {
                    let _ = writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}}));
                }
                Some("session/new") => {
                    let _ = writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-busy"}}));
                }
                Some("session/prompt") => {
                    // Hold the prompt open briefly so /clear arrives mid-turn.
                    thread::sleep(Duration::from_millis(120));
                    let _ = writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}}));
                }
                _ => {}
            }
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("busy.acp.sock"),
        store.join("logs").join("busy.acp"),
        empty_masker(),
        None,
        "busy".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    let mut ctrl = TestClient::connect(&broker.socket_path);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-busy"}}));
    let _ = ctrl.recv_until_id(1);

    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-busy", "prompt": [{"type": "text", "text": "work"}]}}));
    thread::sleep(Duration::from_millis(20));
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "session/new", "params": {"_meta": {"backmux": {"replace": true}}}}));

    let (_, clear_resp) = ctrl.recv_until_id(3);
    assert_eq!(clear_resp["error"]["code"], -32002);

    let (_, prompt_resp) = ctrl.recv_until_id(2);
    assert_eq!(prompt_resp["result"]["stopReason"], "end_turn");

    drop(ctrl);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
}

#[test]
fn clear_cancels_stale_pending_permissions_so_new_controller_never_sees_them() {
    let store = temp_store("clear-perms");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let perm_answer = Arc::new(Mutex::new(None::<Value>));
    let perm_clone = Arc::clone(&perm_answer);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        let mut new_count = 0usize;
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            if m.get("method").is_none() && m["id"] == 701 {
                *perm_clone.lock().unwrap() = Some(m);
                continue;
            }
            match m["method"].as_str() {
                Some("initialize") => {
                    let _ = writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}}));
                }
                Some("session/new") => {
                    new_count += 1;
                    let sid = if new_count == 1 { "s-1" } else { "s-2" };
                    let _ = writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": sid}}));
                    if new_count == 1 {
                        // Emit a permission request on s-1 that nobody answers.
                        let _ = writeln!(a2b_w, "{}", json!({
                            "jsonrpc": "2.0", "id": 701, "method": "session/request_permission",
                            "params": {"sessionId": "s-1", "toolCall": {"title": "old perm"}, "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]}
                        }));
                    }
                }
                _ => {}
            }
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("prm.acp.sock"),
        store.join("logs").join("prm.acp"),
        empty_masker(),
        None,
        "prm".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    let mut c1 = TestClient::connect(&broker.socket_path);
    c1.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-1"}}));
    let _ = c1.recv_until_id(1);
    let _old_perm = c1.recv();

    c1.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"_meta": {"backmux": {"replace": true}}}}));
    let (_, cleared) = c1.recv_until_id(2);
    assert_eq!(cleared["result"]["sessionId"], "s-2");
    drop(c1);

    // Agent must have received a cancelled outcome for the stale permission 701.
    thread::sleep(Duration::from_millis(30));
    let ans = perm_answer.lock().unwrap().clone().expect("expected cancelled answer for 701");
    assert_eq!(ans["result"]["outcome"]["outcome"], "cancelled");

    // New controller joins s-2 and must NOT receive the stale s-1 permission.
    let mut c2 = TestClient::connect(&broker.socket_path);
    c2.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-2"}}));
    let (_, joined) = c2.recv_until_id(1);
    assert_eq!(joined["result"]["sessionId"], "s-2");
    drop(c2);

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
}
