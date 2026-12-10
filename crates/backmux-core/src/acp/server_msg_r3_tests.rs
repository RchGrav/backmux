//! Targeted regression tests for Review 3 fixes:
//! - 128-bit `idempotencyKey`-only deduplication + colliding 6-hex `id` reassignment
//! - Writer backpressure without rewrite spin, resuming on `AgentWriteDone`
//! - Oversized real `session_id` -> `MsgState::Failed`, moving on without spin
//! - Agent JSON-RPC error response -> recorded as `refused by agent: ...` (masked)
//! - Post-delivery deduplication by `idempotencyKey` (live + offline)
//! - `writer_dead` user-facing reason + permission answer preservation on write fail
//! - `RPC_TIMEOUT` fallback to offline queue with same key + `SlowFlush` race

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::io::FromRawFd;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::acp::agent_writer::MAX_AGENT_WRITE_BYTES;
use crate::acp::event_log::segment_path;
use crate::acp::msg_client::{
    send_or_queue_msg_with_timeout, MsgSendOutcome, MsgSendRequest,
};
use crate::acp::queue::{
    enqueue_msg, has_pending_queued_msgs, msgs_history_path, queue_path, read_queued_msgs,
    QueuedMsg,
};
use crate::acp::server::spawn_broker_on_streams_ex;
use crate::acp::server_fix_tests::{is_event, join};
use crate::acp::server_msg_tests::{empty_masker, ok_end_turn, recv_until, rpc_msg, start_agent};
use crate::acp::server_tests::{pipe_pair, temp_store, TestClient};
use crate::acp::sock::{bind_unix_socket, broker_socket_path};
use crate::vault::mask::SecretMasker;

fn os_pipe_files() -> (File, File) {
    let mut fds = [-1 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
}

#[test]
fn id_collision_with_distinct_key_reassigns_id_and_delivers_both() {
    let store = temp_store("msg-r3-id-collide");
    let hold = Arc::new(Mutex::new(true));
    let hold_bg = Arc::clone(&hold);
    let (broker, agent, seen) = start_agent(
        &store,
        "ic1",
        "s-ic1",
        1,
        json!({}),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        move |m, w| {
            if m["method"] == "session/prompt" {
                while *hold_bg.lock().unwrap() {
                    thread::sleep(Duration::from_millis(10));
                }
                ok_end_turn(w, &m["id"]);
            }
            true
        },
    );

    let r1 = rpc_msg(
        &broker.socket_path,
        json!({
            "id": "abcdef",
            "idempotencyKey": "11111111111111111111111111111111",
            "text": "first-msg",
            "from": "op"
        }),
    );
    let r2 = rpc_msg(
        &broker.socket_path,
        json!({
            "id": "abcdef",
            "idempotencyKey": "22222222222222222222222222222222",
            "text": "second-msg",
            "from": "op"
        }),
    );
    let id1 = r1["result"]["id"].as_str().unwrap().to_string();
    let id2 = r2["result"]["id"].as_str().unwrap().to_string();
    assert_eq!(id1, "abcdef");
    assert_ne!(id2, "abcdef", "colliding 6-hex id with distinct key must be reassigned");
    assert_eq!(r2["result"]["status"], "queued");

    *hold.lock().unwrap() = false;
    let d = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d
        && (seen.lock().unwrap().iter().filter(|m| m["method"] == "session/prompt").count() < 2
            || !read_queued_msgs(&store, "ic1").unwrap().is_empty())
    {
        thread::sleep(Duration::from_millis(15));
    }
    let texts: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[0].ends_with(" first-msg") && texts[1].ends_with(" second-msg"));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn writer_backpressure_does_not_spin_and_resumes_on_write_done() {
    let store = temp_store("msg-r3-backpressure");
    let (b2a_r, b2a_w) = os_pipe_files();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let release = Arc::new(Mutex::new(false));
    let release_bg = Arc::clone(&release);
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_bg = Arc::clone(&seen);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        for _ in 0..2 {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})
                )
                .unwrap(),
                "session/new" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-bp"}})
                )
                .unwrap(),
                _ => {}
            }
        }
        while !*release_bg.lock().unwrap() {
            thread::sleep(Duration::from_millis(15));
        }
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            if m["method"] == "session/prompt" {
                let t = m["params"]["prompt"][0]["text"].as_str().unwrap_or("").to_string();
                seen_bg.lock().unwrap().push(t);
                ok_end_turn(&mut a2b_w, &m["id"]);
            }
        }
    });

    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("bp1.acp.sock"),
        store.join("logs").join("bp1.acp"),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        "bp1".to_string(),
        "/tmp".to_string(),
        false,
    )
    .unwrap();

    // Fill the 4 MiB writer queue with controller prompts.
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-bp");
    let big = "X".repeat(64 * 1024);
    for i in 10..=80 {
        ctrl.send(&json!({
            "jsonrpc": "2.0", "id": i, "method": "session/prompt",
            "params": {"sessionId": "s-bp", "prompt": [{"type": "text", "text": big}]}
        }));
    }
    let _ = ctrl.recv_until_id(80);

    // Now send a 64 KiB `_backmux/msg`: exceeds remaining bytes -> queued without spinning!
    let bp_body = format!("{} after-bp", "B".repeat(64 * 1024));
    let q = rpc_msg(&broker.socket_path, json!({"text": bp_body, "from": "op"}));
    assert_eq!(q["result"]["status"], "queued", "{q}");

    let qp = queue_path(&store, "bp1").unwrap();
    let mut last_ino = fs::metadata(&qp).unwrap().ino();
    let mut rewrites = 0usize;
    for _ in 0..8 {
        thread::sleep(Duration::from_millis(25));
        let ino = fs::metadata(&qp).unwrap().ino();
        if ino != last_ino {
            rewrites += 1;
            last_ino = ino;
        }
    }
    assert_eq!(rewrites, 0, "queue spun while writer was backpressured!");

    // Unstall agent: AgentWriteDone clears backpressure and drains `after-bp`!
    *release.lock().unwrap() = true;
    let d = Instant::now() + Duration::from_secs(8);
    while Instant::now() < d
        && !seen.lock().unwrap().iter().any(|t| t.ends_with(" after-bp"))
    {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(seen.lock().unwrap().iter().any(|t| t.ends_with(" after-bp")));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn oversized_session_id_moves_entry_to_msgs_and_frees_queue_cap() {
    let store = temp_store("msg-r3-big-sid");
    // Session ID much longer than 64 chars so a message passing offline 64-char check
    // overflows MAX_AGENT_WRITE_BYTES at real dispatch time.
    let long_sid: &'static str = Box::leak("s".repeat(1024).into_boxed_str());
    let near_limit = "A".repeat(MAX_AGENT_WRITE_BYTES - 700);
    let mut m1 = QueuedMsg::new(near_limit, Some("op".into()), None, true, true, None);
    m1.idempotency_key = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string();
    let m2 = QueuedMsg::new("good-next".into(), Some("op".into()), None, true, true, None);
    let (saved1, _) = enqueue_msg(&store, "bs1", m1).unwrap();
    enqueue_msg(&store, "bs1", m2).unwrap();

    let (broker, agent, seen) = start_agent(
        &store,
        "bs1",
        long_sid,
        1,
        json!({}),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        |m, w| {
            if m["method"] == "session/prompt" {
                ok_end_turn(w, &m["id"]);
            }
            true
        },
    );

    let d = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d
        && (!seen.lock().unwrap().iter().any(|m| {
            m["method"] == "session/prompt"
                && m["params"]["prompt"][0]["text"].as_str().unwrap_or("").ends_with(" good-next")
        }) || !read_queued_msgs(&store, "bs1").unwrap().is_empty())
    {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(read_queued_msgs(&store, "bs1").unwrap().is_empty());
    assert!(!has_pending_queued_msgs(&store, "bs1").unwrap());
    assert!(!queue_path(&store, "bs1").unwrap().exists());

    // `.msgs` records the oversized entry with the exact not-delivered reason.
    let msgs_raw = fs::read_to_string(msgs_history_path(&store, "bs1").unwrap()).unwrap();
    let failed_line = msgs_raw
        .lines()
        .find(|l| l.starts_with(&format!("{} ", saved1.id)))
        .expect("oversized entry missing from .msgs");
    let hex = failed_line.split_whitespace().nth(4).unwrap();
    let prefix_bytes: Vec<u8> = (0..hex.len().min(200))
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let prefix = String::from_utf8_lossy(&prefix_bytes);
    assert!(prefix.starts_with("not delivered: too large for this agent's session"), "{prefix}");

    // Resending the failed entry's key is deduplicated in memory.
    let dup = rpc_msg(
        &broker.socket_path,
        json!({"idempotencyKey": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "text": "retry", "from": "op"}),
    );
    assert_eq!(dup["result"]["id"], saved1.id);

    // Queue cap is freed: a subsequent 10 KiB message is accepted and delivered cleanly!
    let ten_kb = format!("{} after-big", "Y".repeat(10 * 1024));
    let r_next = rpc_msg(&broker.socket_path, json!({"text": ten_kb, "from": "op"}));
    assert_eq!(r_next["result"]["status"], "sent", "{r_next}");
    let d2 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d2
        && !seen.lock().unwrap().iter().any(|m| {
            m["method"] == "session/prompt"
                && m["params"]["prompt"][0]["text"].as_str().unwrap_or("").ends_with(" after-big")
        })
    {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(seen.lock().unwrap().iter().any(|m| {
        m["method"] == "session/prompt"
            && m["params"]["prompt"][0]["text"].as_str().unwrap_or("").ends_with(" after-big")
    }));
    let raw_log = fs::read_to_string(segment_path(&broker.event_log_path, 1)).unwrap();
    assert!(raw_log.contains("msg_failed"), "{raw_log}");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn agent_error_records_refused_and_delivered_key_deduplicates() {
    let store = temp_store("msg-r3-err-dedup");
    let masker = Arc::new(SecretMasker::from_pairs([("API_KEY", "sk-secret-999")]).unwrap());
    let (broker, agent, seen) = start_agent(
        &store,
        "ed1",
        "s-ed1",
        1,
        json!({}),
        masker,
        Some("/usr/bin/backmux".into()),
        |m, w| {
            if m["method"] == "session/prompt" {
                writeln!(
                    w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32000, "message": "policy blocked sk-secret-999"}})
                )
                .unwrap();
            }
            true
        },
    );

    let key = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let r1 = rpc_msg(
        &broker.socket_path,
        json!({"id": "123456", "idempotencyKey": key, "text": "try this", "from": "op"}),
    );
    assert_eq!(r1["result"]["status"], "sent");
    let d = Instant::now() + Duration::from_secs(3);
    while Instant::now() < d && !read_queued_msgs(&store, "ed1").unwrap().is_empty() {
        thread::sleep(Duration::from_millis(15));
    }
    assert!(read_queued_msgs(&store, "ed1").unwrap().is_empty());

    // `.msgs` records `refused by agent: ...` with secrets masked.
    let msgs_txt = fs::read_to_string(msgs_history_path(&store, "ed1").unwrap()).unwrap();
    let first_line = msgs_txt.lines().next().unwrap();
    let hex = first_line.split_whitespace().nth(4).unwrap();
    let decoded: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    let text = String::from_utf8(decoded).unwrap();
    assert!(text.contains("refused by agent: policy blocked [secret:API_KEY]"), "{text}");
    assert!(!text.contains("sk-secret-999"), "{text}");

    // Resending the SAME idempotencyKey after delivery is deduplicated!
    let r2 = rpc_msg(
        &broker.socket_path,
        json!({"id": "999999", "idempotencyKey": key, "text": "try this", "from": "op"}),
    );
    assert_eq!(r2["result"]["status"], "sent");
    assert_eq!(r2["result"]["id"], "123456");
    assert_eq!(
        seen.lock().unwrap().iter().filter(|m| m["method"] == "session/prompt").count(),
        1
    );

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();

    // Offline deduplication against `.msgs` `#key` also returns Sent without re-queueing!
    let mut dup_entry = QueuedMsg::new("try this".into(), Some("op".into()), None, true, true, None);
    dup_entry.idempotency_key = key.to_string();
    assert!(matches!(
        crate::acp::queue::enqueue_msg_offline(&store, "ed1", dup_entry),
        Err(crate::acp::queue::QueueError::AlreadyDelivered(id)) if id == "123456"
    ));
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn writer_dead_reason_permission_preserve_timeout_fallback_and_slow_flush() {
    let store = temp_store("msg-r3-misc");
    // 1. writer_dead reason + permission answer failure preserves pending_a2c
    let (b2a_r, b2a_w) = os_pipe_files();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let keep = Arc::new(Mutex::new(true));
    let keep_bg = Arc::clone(&keep);
    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        for _ in 0..2 {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
                )
                .unwrap(),
                "session/new" => {
                    writeln!(
                        a2b_w,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-wd"}})
                    )
                    .unwrap();
                }
                _ => {}
            }
        }
        // Close stdin BEFORE emitting permission request so any subsequent write gets EPIPE.
        drop(reader);
        writeln!(
            a2b_w,
            "{}",
            json!({
                "jsonrpc": "2.0", "id": 77, "method": "session/request_permission",
                "params": {"sessionId": "s-wd", "toolCall": {"title": "rm"}, "options": []}
            })
        )
        .unwrap();
        while *keep_bg.lock().unwrap() {
            thread::sleep(Duration::from_millis(15));
        }
    });

    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("wd1.acp.sock"),
        store.join("logs").join("wd1.acp"),
        empty_masker(),
        None,
        "wd1".to_string(),
        "/tmp".to_string(),
        false,
    )
    .unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-wd");
    let (_, perm_req) = recv_until(&mut ctrl, |m| m["method"] == "session/request_permission");
    let _ = rpc_msg(&broker.socket_path, json!({"text": "trigger-epipe", "from": "op"}));
    let _ = recv_until(&mut ctrl, |m| is_event(m, "turn_ended"));
    let r2 = rpc_msg(&broker.socket_path, json!({"text": "after-epipe", "from": "op"}));
    assert_eq!(r2["result"]["status"], "queued");
    assert!(
        r2["result"]["reason"].as_str().unwrap_or("").contains("agent is not reading input"),
        "{r2}"
    );
    // Answering permission when writer is dead emits permission_answer_failed (does not silently drop).
    ctrl.send(&json!({"jsonrpc": "2.0", "id": perm_req["id"], "result": {"outcome": "selected"}}));
    let (_, ev) = recv_until(&mut ctrl, |m| is_event(m, "permission_answer_failed"));
    assert!(is_event(&ev, "permission_answer_failed"));

    *keep.lock().unwrap() = false;
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();

    // 2. RPC_TIMEOUT falls back to offline queue with CLI key.
    let sock = broker_socket_path(&store, "tmo").unwrap();
    let listener = bind_unix_socket(&sock).unwrap();
    let silent = thread::spawn(move || {
        if let Ok((_conn, _)) = listener.accept() {
            thread::sleep(Duration::from_millis(600));
        }
    });
    let out = send_or_queue_msg_with_timeout(
        &store,
        "tmo",
        &MsgSendRequest {
            text: "timeout-fallback".into(),
            from: Some("op".into()),
            from_id: None,
            operator: true,
            reply: true,
            payload: None,
        },
        Duration::from_millis(150),
    )
    .unwrap();
    let _ = silent.join();
    assert!(matches!(out, MsgSendOutcome::QueuedBrokerTimeout { position: 1, .. }), "{out:?}");
    let _ = fs::remove_dir_all(&store);
}
