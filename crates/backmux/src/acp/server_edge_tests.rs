//! Edge-case integration tests for the durable ACP broker server:
//! - Controller disconnect & `_backmux/take_control` mid `fs/read_text_file` and permission
//! - `session/cancel` cancelling pending permissions
//! - Agent exit with open `session/prompt` (`-32603` + `agent_exited`)
//! - Broker restart: `session/resume` succeeding without logging the agent's
//!   history replay again, AND fallback to `session/new` in log segment 2
//! - Slow observer overflowing 4 MiB queue while controller continues unaffected
//! - Oversized client line returning `-32700` directly

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{json, Value};

use crate::acp::event_log::{segment_path, EventLog};
use crate::acp::server::spawn_broker_on_streams;
use crate::acp::server_tests::{pipe_pair, temp_store, TestClient};
use crate::vault::mask::SecretMasker;
use crate::MAX_LINE_BYTES;

fn empty_masker() -> Arc<SecretMasker> {
    Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap())
}

#[test]
fn controller_disconnect_and_take_control_reissue_pending_fs_and_permission() {
    let store = temp_store("a2c-reissue");
    let (denied, denial) = std::sync::mpsc::channel();
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let agent_answers = Arc::new(Mutex::new(Vec::<Value>::new()));
    let ans_clone = Arc::clone(&agent_answers);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        for _ in 0..2 {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            let r = if m["method"] == "initialize" {
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})
            } else {
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-reissue"}})
            };
            writeln!(a2b_w, "{r}").unwrap();
        }
        // Wait for controller's prompt, then trigger two concurrent a2c requests.
        line.clear();
        reader.read_line(&mut line).unwrap();
        let prompt_msg: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(prompt_msg["method"], "session/prompt");
        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": 501, "method": "fs/read_text_file", "params": {"path": "/etc/hosts"}})).unwrap();
        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": 502, "method": "session/request_permission", "params": {"sessionId": "s-reissue", "toolCall": {"title": "write_file"}, "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]}})).unwrap();

        // When c1 disconnects leaving no controller, 502 is denied immediately.
        line.clear();
        reader.read_line(&mut line).unwrap();
        ans_clone.lock().unwrap().push(serde_json::from_str(line.trim()).unwrap());

        denied.send(()).unwrap();
        // Wait for c2's prompt, then send permission 503 while c2 is attached for c3 take_control handover.
        line.clear();
        reader.read_line(&mut line).unwrap();
        let prompt2: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(prompt2["method"], "session/prompt");
        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": 503, "method": "session/request_permission", "params": {"sessionId": "s-reissue", "toolCall": {"title": "write_file_2"}, "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]}})).unwrap();

        for _ in 0..2 {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            ans_clone.lock().unwrap().push(serde_json::from_str(line.trim()).unwrap());
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("r1.acp.sock"),
        store.join("logs").join("r1.acp"),
        empty_masker(),
        Some("backmux".to_string()),
        "r1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    // c1 connects as controller, prompts, receives both a2c requests, then disconnects without answering.
    let mut c1 = TestClient::connect(&broker.socket_path);
    c1.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-reissue"}}));
    let _ = c1.recv_until_id(1);
    c1.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-reissue", "prompt": []}}));
    let recv_a2c = |c: &mut TestClient| loop {
        let m = c.recv();
        if m.get("id").is_some() && m.get("method").is_some() {
            return m;
        }
    };
    let r_a = recv_a2c(&mut c1);
    let _r_b = recv_a2c(&mut c1);
    let c1_fs_id = r_a["id"].clone();
    drop(c1);
    // A new connection can register as an observer before the broker processes EOF.
    denial.recv_timeout(std::time::Duration::from_secs(5)).unwrap();

    // c2 connects as new controller and receives preserved fs/read_text_file with a fresh ID
    // (permission 502 was denied when no controller remained).
    let mut c2 = TestClient::connect(&broker.socket_path);
    c2.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-reissue"}}));
    let _ = c2.recv_until_id(1);
    let r2_a = recv_a2c(&mut c2);
    assert_eq!(r2_a["method"], "fs/read_text_file");
    assert_ne!(r2_a["id"], c1_fs_id);
    c2.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-reissue", "prompt": []}}));
    let r2_b = recv_a2c(&mut c2);
    assert_eq!(r2_b["method"], "session/request_permission");

    // c3 joins as observer, then calls _backmux/take_control mid-request -> receives BOTH with fresh IDs.
    let mut c3 = TestClient::connect(&broker.socket_path);
    c3.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-reissue"}}));
    let _ = c3.recv_until_id(1);
    c3.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "_backmux/take_control", "params": {}}));
    let _ = c3.recv_until_id(2);

    let r3_a = recv_a2c(&mut c3);
    let r3_b = recv_a2c(&mut c3);
    assert_ne!(r3_a["id"], r2_a["id"]);
    assert_ne!(r3_b["id"], r2_b["id"]);

    // c3 answers both requests.
    for req in [&r3_a, &r3_b] {
        let res = if req["method"] == "fs/read_text_file" {
            json!({"content": "127.0.0.1 localhost"})
        } else {
            json!({"outcome": {"outcome": "selected", "optionId": "ok"}})
        };
        c3.send(&json!({"jsonrpc": "2.0", "id": req["id"], "result": res}));
    }

    agent.join().unwrap();
    let answers = agent_answers.lock().unwrap().clone();
    assert_eq!(answers.len(), 3);
    assert!(answers.iter().any(|a| a["id"] == 502 && a["result"]["outcome"]["outcome"] == "cancelled"));
    assert!(answers.iter().any(|a| a["id"] == 501 && a["result"]["content"] == "127.0.0.1 localhost"));
    assert!(answers.iter().any(|a| a["id"] == 503 && a["result"]["outcome"]["optionId"] == "ok"));

    broker.shutdown_and_join().unwrap();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn session_cancel_cancels_pending_permissions() {
    let store = temp_store("cancel-perm");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let got_cancel_outcome = Arc::new(Mutex::new(Value::Null));
    let out_clone = Arc::clone(&got_cancel_outcome);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        for _ in 0..2 {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            let r = if m["method"] == "initialize" {
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})
            } else {
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-cancel"}})
            };
            writeln!(a2b_w, "{r}").unwrap();
        }
        // Wait for controller's prompt before sending permission request 601.
        line.clear();
        reader.read_line(&mut line).unwrap();
        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": 601, "method": "session/request_permission", "params": {"sessionId": "s-cancel", "toolCall": {"title": "rm"}, "options": []}})).unwrap();
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            if m.get("id") == Some(&json!(601)) {
                *out_clone.lock().unwrap() = m["result"]["outcome"].clone();
                break;
            }
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("c1.acp.sock"),
        store.join("logs").join("c1.acp"),
        empty_masker(),
        Some("backmux".to_string()),
        "c1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    let mut ctrl = TestClient::connect(&broker.socket_path);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-cancel"}}));
    let _ = ctrl.recv_until_id(1);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-cancel", "prompt": []}}));
    loop {
        let m = ctrl.recv();
        if m["method"] == "session/request_permission" {
            break;
        }
    }
    ctrl.send(&json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s-cancel"}}));

    agent.join().unwrap();
    assert_eq!(*got_cancel_outcome.lock().unwrap(), json!({"outcome": "cancelled"}));

    broker.shutdown_and_join().unwrap();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn agent_exit_with_open_prompt_returns_32603_and_agent_exited_event() {
    let store = temp_store("agent-exit");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        for _ in 0..3 {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            if m["method"] == "initialize" {
                writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})).unwrap();
            } else if m["method"] == "session/new" {
                writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-exit"}})).unwrap();
            } else if m["method"] == "session/prompt" {
                // Exit abruptly without answering the prompt!
                break;
            }
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("e1.acp.sock"),
        store.join("logs").join("e1.acp"),
        empty_masker(),
        Some("backmux".to_string()),
        "e1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    let mut ctrl = TestClient::connect(&broker.socket_path);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-exit"}}));
    let _ = ctrl.recv_until_id(1);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 42, "method": "session/prompt", "params": {"sessionId": "s-exit", "prompt": [{"type": "text", "text": "crash"}]}}));

    let (notifs, resp) = ctrl.recv_until_id(42);
    assert_eq!(resp["error"]["code"], -32603);
    assert_eq!(resp["error"]["message"], "agent exited");
    assert!(resp["error"]["data"].get("code").is_some());
    assert!(notifs.iter().any(|n| n["method"] == "_backmux/event" && n["params"]["event"]["type"] == "agent_exited"));

    agent.join().unwrap();
    broker.join().unwrap();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn broker_restart_session_resume_and_fallback_session_replaced() {
    let store = temp_store("restart");
    let sock = store.join("console").join("rs1.acp.sock");
    let log = store.join("logs").join("rs1.acp");

    // 1. Initial run: creates sess-1 and logs an update "u1".
    {
        let (b2a_r, b2a_w) = pipe_pair();
        let (a2b_r, mut a2b_w) = pipe_pair();
        let agent = thread::spawn(move || {
            let mut reader = BufReader::new(b2a_r);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let m: Value = serde_json::from_str(line.trim()).unwrap();
                line.clear();
                match m["method"].as_str().unwrap_or("") {
                    "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})).unwrap(),
                    "session/new" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "sess-1"}})).unwrap(),
                    "session/prompt" => {
                        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "sess-1", "update": {"sessionUpdate": "agent_message_chunk", "text": "u1"}}})).unwrap();
                        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})).unwrap();
                    }
                    _ => {}
                }
            }
        });
        let broker = spawn_broker_on_streams(BufReader::new(a2b_r), b2a_w, sock.clone(), log.clone(), empty_masker(), Some("backmux".to_string()), "rs1".to_string(), "/tmp".to_string()).unwrap();
        let mut c = TestClient::connect(&sock);
        c.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "sess-1"}}));
        let _ = c.recv_until_id(1);
        c.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "sess-1", "prompt": []}}));
        let _ = c.recv_until_id(2);
        broker.shutdown_and_join().unwrap();
        let _ = agent.join();
    }

    // 2. Restart where agent succeeds on session/resume and, as ACP agents do,
    // replays its history ("u1") before answering. The broker keeps segment 1
    // and does not log that history again, so "u1" is replayed once.
    {
        let (b2a_r, b2a_w) = pipe_pair();
        let (a2b_r, mut a2b_w) = pipe_pair();
        let resumed_sid = Arc::new(Mutex::new(String::new()));
        let r_clone = Arc::clone(&resumed_sid);
        let agent = thread::spawn(move || {
            let mut reader = BufReader::new(b2a_r);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let m: Value = serde_json::from_str(line.trim()).unwrap();
                line.clear();
                match m["method"].as_str().unwrap_or("") {
                    "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})).unwrap(),
                    "session/resume" => {
                        *r_clone.lock().unwrap() = m["params"]["sessionId"].as_str().unwrap().to_string();
                        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "sess-1", "update": {"sessionUpdate": "agent_message_chunk", "text": "u1"}}})).unwrap();
                        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "sess-1"}})).unwrap();
                    }
                    _ => {}
                }
            }
        });
        let broker = spawn_broker_on_streams(BufReader::new(a2b_r), b2a_w, sock.clone(), log.clone(), empty_masker(), Some("backmux".to_string()), "rs1".to_string(), "/tmp".to_string()).unwrap();
        assert_eq!(*resumed_sid.lock().unwrap(), "sess-1");
        let mut c = TestClient::connect(&sock);
        c.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "sess-1"}}));
        let (replayed, resp) = c.recv_until_id(1);
        assert_eq!(resp["result"]["sessionId"], "sess-1");
        assert_eq!(replayed.iter().filter(|m| m["params"]["update"]["text"] == "u1").count(), 1);
        assert_eq!(fs::read_to_string(segment_path(&log, 1)).unwrap().matches("\"u1\"").count(), 1);
        assert!(!segment_path(&log, 2).exists());
        broker.shutdown_and_join().unwrap();
        let _ = agent.join();
    }

    // 3. Restart where agent refuses session/resume -> falls back to session/new (sess-2),
    // logs session_replaced, rejects sess-1 with -32602, and does NOT mix u1 into replay.
    {
        let (b2a_r, b2a_w) = pipe_pair();
        let (a2b_r, mut a2b_w) = pipe_pair();
        let agent = thread::spawn(move || {
            let mut reader = BufReader::new(b2a_r);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 0 {
                let m: Value = serde_json::from_str(line.trim()).unwrap();
                line.clear();
                match m["method"].as_str().unwrap_or("") {
                    "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})).unwrap(),
                    "session/resume" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32002, "message": "Session not found"}})).unwrap(),
                    "session/new" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "sess-2"}})).unwrap(),
                    _ => {}
                }
            }
        });
        let broker = spawn_broker_on_streams(BufReader::new(a2b_r), b2a_w, sock.clone(), log.clone(), empty_masker(), Some("backmux".to_string()), "rs1".to_string(), "/tmp".to_string()).unwrap();
        let mut c = TestClient::connect(&sock);
        c.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "sess-1"}}));
        let err = c.recv();
        assert_eq!(err["error"]["code"], -32602);
        assert_eq!(err["error"]["data"]["sessionId"], "sess-2");

        c.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/resume", "params": {"sessionId": "sess-2"}}));
        let (replayed, resp) = c.recv_until_id(2);
        assert_eq!(resp["result"]["sessionId"], "sess-2");
        assert!(replayed.iter().any(|m| m["method"] == "_backmux/event" && m["params"]["event"]["type"] == "session_replaced" && m["params"]["event"]["old"] == "sess-1" && m["params"]["event"]["new"] == "sess-2"));
        assert!(replayed.iter().all(|m| m["params"]["update"]["text"] != "u1"), "must not mix old session updates into new session replay");
        // The new session has segment 2; sequence numbers continue from segment 1.
        let seg1_last = EventLog::read_from(segment_path(&log, 1), 0).unwrap().last().unwrap().seq;
        let seg2 = EventLog::read_from(segment_path(&log, 2), 0).unwrap();
        assert!(seg2.first().unwrap().seq > seg1_last);
        assert!(replayed.iter().filter_map(|m| m["params"]["seq"].as_u64()).all(|s| s > seg1_last));
        broker.shutdown_and_join().unwrap();
        let _ = agent.join();
    }

    let _ = fs::remove_dir_all(&store);
}

#[test]
fn slow_observer_overflows_4mib_queue_and_oversized_line_gets_32700() {
    let store = temp_store("overflow");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap() > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})).unwrap(),
                "session/new" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-ovf"}})).unwrap(),
                "session/prompt" => {
                    let blob = "x".repeat(128 * 1024);
                    // Emit ~6 MiB of updates so a non-reading observer exceeds 4 MiB.
                    for i in 0..48 {
                        writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s-ovf", "update": {"sessionUpdate": "agent_message_chunk", "i": i, "text": blob}}})).unwrap();
                    }
                    writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})).unwrap();
                }
                _ => {}
            }
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("ov1.acp.sock"),
        store.join("logs").join("ov1.acp"),
        empty_masker(),
        Some("backmux".to_string()),
        "ov1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    // Controller and slow observer both join.
    let mut ctrl = TestClient::connect(&broker.socket_path);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-ovf"}}));
    let _ = ctrl.recv_until_id(1);

    let mut slow_obs = TestClient::connect(&broker.socket_path);
    slow_obs.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "s-ovf"}}));
    let _ = slow_obs.recv_until_id(1);
    // slow_obs now stops reading completely!

    // Controller triggers 6 MiB flood and reads everything cleanly.
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-ovf", "prompt": []}}));
    let (notifs, resp) = ctrl.recv_until_id(2);
    assert_eq!(resp["result"]["stopReason"], "end_turn");
    assert!(notifs.iter().any(|n| n["method"] == "_backmux/event" && n["params"]["event"]["type"] == "client_overflow"));
    drop(slow_obs);

    // Oversized client line (> MAX_LINE_BYTES) returns -32700 directly and client stays usable.
    let mut big_client = TestClient::connect(&broker.socket_path);
    let chunk = vec![b'a'; 65536];
    let mut sent = 0usize;
    while sent <= MAX_LINE_BYTES + 1024 {
        big_client.writer.write_all(&chunk).unwrap();
        sent += chunk.len();
    }
    big_client.writer.write_all(b"\n").unwrap();
    big_client.writer.flush().unwrap();
    let parse_err = big_client.recv();
    assert_eq!(parse_err["error"]["code"], -32700);

    // Subsequent valid request on the same connection still works.
    big_client.send(&json!({"jsonrpc": "2.0", "id": 9, "method": "initialize", "params": {"protocolVersion": 2}}));
    let ok_init = big_client.recv();
    assert_eq!(ok_init["id"], 9);
    assert_eq!(ok_init["result"]["protocolVersion"], 2);

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}
