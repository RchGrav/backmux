//! Targeted regression tests for 200 KB stalled-agent sends, deduplication,
//! EOF fallback, non-UTF-8 queue preservation, pre-init buffer cap, and offline
//! 20/min rate limiting.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::io::FromRawFd;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::acp::msg_client::{send_or_queue_msg, MsgSendOutcome, MsgSendRequest};
use crate::acp::queue::{enqueue_msg, queue_path, read_queued_msgs, QueuedMsg, MAX_QUEUE_LEN};
use crate::acp::server::spawn_broker_on_streams_ex;
use crate::acp::server_msg_tests::{empty_masker, ok_end_turn, rpc_msg, start_agent};
use crate::acp::server_tests::{pipe_pair, temp_store, TestClient};
use crate::acp::sock::{bind_unix_socket, broker_socket_path};

fn os_pipe_files() -> (File, File) {
    let mut fds = [-1 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
}

#[test]
fn large_200kb_msg_to_stalled_agent_returns_promptly_and_deduplicates() {
    let store = temp_store("msg-200k-stall");
    let (b2a_r, b2a_w) = os_pipe_files();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let stop_agent = Arc::new(Mutex::new(false));
    let stop_bg = Arc::clone(&stop_agent);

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
                "session/new" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-200k"}})
                )
                .unwrap(),
                _ => {}
            }
        }
        while !*stop_bg.lock().unwrap() {
            thread::sleep(Duration::from_millis(15));
        }
        drop(reader);
    });

    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("st2.acp.sock"),
        store.join("logs").join("st2.acp"),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        "st2".to_string(),
        "/tmp".to_string(),
        false,
    )
    .unwrap();

    // 200 KB exceeds the 64 KiB Linux pipe buffer, yet send_or_queue_msg returns promptly!
    let t0 = Instant::now();
    let res = send_or_queue_msg(
        &store,
        "st2",
        &MsgSendRequest {
            text: "Z".repeat(200 * 1024),
            from: Some("op".into()),
            from_id: None,
            operator: true,
            reply: true,
            payload: None,
        },
    )
    .unwrap();
    assert!(t0.elapsed() < Duration::from_secs(2), "200KB send stalled: {:?}", t0.elapsed());
    assert!(matches!(res, MsgSendOutcome::Sent { .. }), "{res:?}");

    // Duplicate id/idempotencyKey over RPC deduplicates to a single queue entry.
    let fixed_id = "abc123";
    let fixed_key = "11112222333344445555666677778888";
    let d1 = rpc_msg(
        &broker.socket_path,
        json!({"id": fixed_id, "idempotencyKey": fixed_key, "text": "dup-check", "from": "op"}),
    );
    let d2 = rpc_msg(
        &broker.socket_path,
        json!({"id": fixed_id, "idempotencyKey": fixed_key, "text": "dup-check", "from": "op"}),
    );
    assert_eq!(d1["result"]["id"], fixed_id);
    assert_eq!(d2["result"]["id"], fixed_id);
    assert_eq!(
        read_queued_msgs(&store, "st2").unwrap().iter().filter(|m| m.id == fixed_id).count(),
        1
    );

    broker.shutdown_and_join().unwrap();
    *stop_agent.lock().unwrap() = true;
    let _ = agent.join();

    // EOF/reset mid-RPC falls back to offline queue with CLI-generated id/key.
    let sock = broker_socket_path(&store, "rst").unwrap();
    let listener = bind_unix_socket(&sock).unwrap();
    let dropper = thread::spawn(move || {
        if let Ok((conn, _)) = listener.accept() {
            drop(conn);
        }
    });
    let off = send_or_queue_msg(
        &store,
        "rst",
        &MsgSendRequest {
            text: "reset-fallback".into(),
            from: Some("op".into()),
            from_id: None,
            operator: true,
            reply: true,
            payload: None,
        },
    )
    .unwrap();
    let _ = dropper.join();
    assert!(matches!(off, MsgSendOutcome::QueuedBrokerDown { position: 1, .. }), "{off:?}");
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn non_utf8_line_in_queue_preserved_verbatim_while_valid_entries_deliver() {
    let store = temp_store("msg-nonutf8");
    fs::create_dir_all(&store).unwrap();
    let qp = queue_path(&store, "nu1").unwrap();
    let mut valid = QueuedMsg::new("valid-after-bad".into(), Some("op".into()), None, true, true, None);
    valid.id = "dead01".into();
    valid.idempotency_key = "a".repeat(32);
    let bad_raw: &[u8] = b"\xff\xfe\x80 not utf8 line";
    let mut raw = Vec::new();
    raw.extend_from_slice(bad_raw);
    raw.push(b'\n');
    raw.extend_from_slice(serde_json::to_string(&valid).unwrap().as_bytes());
    raw.push(b'\n');
    fs::write(&qp, &raw).unwrap();

    let (broker, agent, seen) = start_agent(
        &store,
        "nu1",
        "s-nu1",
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
    while Instant::now() < d && !read_queued_msgs(&store, "nu1").unwrap().is_empty() {
        thread::sleep(Duration::from_millis(20));
    }
    assert!(seen.lock().unwrap().iter().any(|m| {
        m["method"] == "session/prompt"
            && m["params"]["prompt"][0]["text"].as_str().unwrap_or("").ends_with(" valid-after-bad")
    }));
    let remaining_bytes = fs::read(&qp).unwrap();
    let mut expected = bad_raw.to_vec();
    expected.push(b'\n');
    assert_eq!(remaining_bytes, expected);

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn pre_init_deferred_buffer_capped_and_offline_rate_limit_enforced() {
    let store = temp_store("msg-preinit-cap");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let allow_init = Arc::new(Mutex::new(false));
    let allow_bg = Arc::clone(&allow_init);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => {
                    while !*allow_bg.lock().unwrap() {
                        thread::sleep(Duration::from_millis(15));
                    }
                    writeln!(
                        a2b_w,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
                    )
                    .unwrap();
                }
                "session/new" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-cap"}})
                )
                .unwrap(),
                _ => {}
            }
        }
    });

    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("pc1.acp.sock"),
        store.join("logs").join("pc1.acp"),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        "pc1".to_string(),
        "/tmp".to_string(),
        true,
    )
    .unwrap();

    // Send 4 x 400 KiB non-_backmux requests during initialize (> 1 MiB cap).
    let mut c = TestClient::connect(&broker.socket_path);
    let pad = "P".repeat(400 * 1024);
    for id in 1..=4 {
        c.send(&json!({"jsonrpc": "2.0", "id": id, "method": "x/flood", "params": {"p": pad}}));
    }
    let resp = c.recv_until_id(4).1;
    assert_eq!(resp["error"]["code"], -32603, "{resp}");
    assert!(resp["error"]["message"].as_str().unwrap_or("").contains("buffer full"), "{resp}");

    *allow_init.lock().unwrap() = true;
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();

    // Offline 20/min rate limit: 20 succeed, 21st refused.
    for i in 1..=20 {
        let out = send_or_queue_msg(
            &store,
            "off1",
            &MsgSendRequest {
                text: format!("off-{i}"),
                from: Some("op".into()),
                from_id: None,
                operator: true,
                reply: true,
                payload: None,
            },
        )
        .unwrap();
        assert!(matches!(out, MsgSendOutcome::QueuedBrokerDown { position, .. } if position == i));
    }
    let err21 = send_or_queue_msg(
        &store,
        "off1",
        &MsgSendRequest {
            text: "off-21".into(),
            from: Some("op".into()),
            from_id: None,
            operator: true,
            reply: true,
            payload: None,
        },
    )
    .unwrap_err();
    assert!(err21.to_string().contains("rate limit: 20 messages a minute"), "{err21}");

    // Queue-full is checked BEFORE consuming a rate-limit slot.
    for i in 1..=MAX_QUEUE_LEN {
        let mut m = QueuedMsg::new(format!("old-{i}"), Some("op".into()), None, true, true, None);
        m.ts_ms = 1_000; // older than 60s
        enqueue_msg(&store, "qf1", m).unwrap();
    }
    for _ in 0..25 {
        let out = send_or_queue_msg(
            &store,
            "qf1",
            &MsgSendRequest {
                text: "overflow".into(),
                from: Some("op".into()),
                from_id: None,
                operator: true,
                reply: true,
                payload: None,
            },
        )
        .unwrap();
        assert!(matches!(out, MsgSendOutcome::QueueFull(_)), "{out:?}");
    }
    let _ = fs::remove_dir_all(&store);
}
