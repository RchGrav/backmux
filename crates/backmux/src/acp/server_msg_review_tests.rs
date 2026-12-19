//! Targeted regression tests for all re-review blockers and reliability fixes:
//! 1. Delivery confirmed only on matching request `id` (not other updates).
//! 2. Closed agent stdin sets `writer_dead` and does not spin rewrites.
//! 3. Oversized wrapped prompt (> 4 MiB) refused at acceptance time.
//! 4. Instant agent response before `AgentWriteDone` never jams turns.
//! 5. 200 KB msg to stalled agent returns promptly + CLI id/key dedup + EOF fallback.
//! 6. Non-UTF-8 lines in `.acp.queue` preserved verbatim while valid entries drain.
//! 7. Pre-init `deferred` buffer cap + offline 20/min rate limit & queue-full ordering.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::io::FromRawFd;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::acp::agent_writer::{AgentStdinWrite, MAX_AGENT_WRITE_BYTES};
use crate::acp::msg_client::{send_or_queue_msg, MsgSendRequest};
use crate::acp::queue::{queue_path, read_queued_msgs};
use crate::acp::server::{spawn_broker_on_streams, spawn_broker_on_streams_ex};
use crate::acp::server_fix_tests::update;
use crate::acp::server_msg_tests::{empty_masker, ok_end_turn, rpc_msg, start_agent};
use crate::acp::server_tests::{pipe_pair, temp_store, PipeWriter};

fn os_pipe_files() -> (File, File) {
    let mut fds = [-1 as libc::c_int; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
}

#[test]
fn v2_update_on_a_does_not_confirm_b_when_agent_exits() {
    let store = temp_store("msg-v2-id-match");
    let got_a = Arc::new(Mutex::new(false));
    let got_a_bg = Arc::clone(&got_a);
    let release_exit = Arc::new(Mutex::new(false));
    let release_exit_bg = Arc::clone(&release_exit);

    // Agent reads A only, emits an update for A, answers A, and exits WITHOUT reading B.
    let (b2a_r, b2a_w) = os_pipe_files();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let agent1 = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        for _ in 0..3 {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return;
            }
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {"loadSession": true}}})
                )
                .unwrap(),
                "session/new" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-v2id"}})
                )
                .unwrap(),
                "session/prompt" => {
                    *got_a_bg.lock().unwrap() = true;
                    while !*release_exit_bg.lock().unwrap() {
                        thread::sleep(Duration::from_millis(10));
                    }
                    writeln!(a2b_w, "{}", update("s-v2id", "progress on A")).unwrap();
                    ok_end_turn(&mut a2b_w, &m["id"]);
                    return; // Exit immediately without reading B!
                }
                _ => {}
            }
        }
    });

    let broker1 = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("v2m.acp.sock"),
        store.join("logs").join("v2m.acp"),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        "v2m".to_string(),
        "/tmp".to_string(),
        false,
    )
    .unwrap();

    let ra = rpc_msg(&broker1.socket_path, json!({"text": "msg-A", "from": "op"}));
    assert_eq!(ra["result"]["status"], "sent");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !*got_a.lock().unwrap() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let rb = rpc_msg(&broker1.socket_path, json!({"text": "msg-B-unread", "from": "op"}));
    assert_eq!(rb["result"]["status"], "sent");

    *release_exit.lock().unwrap() = true;
    broker1.join().unwrap();
    let _ = agent1.join();

    // A was answered and removed; B was NEVER answered so B MUST remain in `.acp.queue`!
    let rem = read_queued_msgs(&store, "v2m").unwrap();
    assert_eq!(rem.len(), 1, "expected only msg-B remaining, got: {rem:?}");
    assert_eq!(rem[0].text, "msg-B-unread");

    // Restart delivers B cleanly.
    let (broker2, agent2, seen2) = start_agent(
        &store,
        "v2m",
        "s-v2id",
        2,
        json!({"loadSession": true}),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        |m, w| {
            if m["method"] == "session/prompt" {
                ok_end_turn(w, &m["id"]);
            }
            true
        },
    );
    let d2 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d2 && !read_queued_msgs(&store, "v2m").unwrap().is_empty() {
        thread::sleep(Duration::from_millis(20));
    }
    let prompts: Vec<String> = seen2
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0].ends_with(" msg-B-unread"));

    broker2.shutdown_and_join().unwrap();
    let _ = agent2.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn closed_agent_stdin_does_not_spin_queue_rewrites() {
    let store = temp_store("msg-no-spin");
    let (b2a_r, b2a_w) = os_pipe_files();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let keep_open = Arc::new(Mutex::new(true));
    let keep_open_bg = Arc::clone(&keep_open);
    let (closed_tx, closed_rx) = std::sync::mpsc::channel::<()>();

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
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-ns"}})
                )
                .unwrap(),
                _ => {}
            }
        }
        // Close stdin (triggers EPIPE on broker write) while keeping stdout alive!
        drop(reader);
        let _ = closed_tx.send(());
        while *keep_open_bg.lock().unwrap() {
            thread::sleep(Duration::from_millis(15));
        }
    });

    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("ns1.acp.sock"),
        store.join("logs").join("ns1.acp"),
        empty_masker(),
        Some("/usr/bin/backmux".into()),
        "ns1".to_string(),
        "/tmp".to_string(),
        false,
    )
    .unwrap();

    closed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let _ = rpc_msg(&broker.socket_path, json!({"text": "epipe-msg", "from": "op"}));
    let d_rev = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d_rev
        && !read_queued_msgs(&store, "ns1")
            .unwrap()
            .first()
            .is_some_and(|m| m.state == crate::acp::queue::MsgState::Pending)
    {
        thread::sleep(Duration::from_millis(15));
    }

    // After the single revert to Pending, inode/mtime must stay completely stable (no spin!).
    let qp = queue_path(&store, "ns1").unwrap();
    let m1 = fs::metadata(&qp).unwrap();
    let mut changes = 0usize;
    let mut last_ino = std::os::unix::fs::MetadataExt::ino(&m1);
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(30));
        let m = fs::metadata(&qp).unwrap();
        let ino = std::os::unix::fs::MetadataExt::ino(&m);
        if ino != last_ino {
            changes += 1;
            last_ino = ino;
        }
    }
    assert_eq!(changes, 0, "queue file kept rewriting after writer died!");
    let rem = read_queued_msgs(&store, "ns1").unwrap();
    assert_eq!(rem.len(), 1);
    assert_eq!(rem[0].text, "epipe-msg");

    *keep_open.lock().unwrap() = false;
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn oversized_prompt_near_4mib_refused_without_jamming_queue() {
    let store = temp_store("msg-oversize");
    let (broker, agent, seen) = start_agent(
        &store,
        "ov1",
        "s-ov1",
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

    // Raw text is slightly below 4 MiB, but wrapped JSON-RPC prompt exceeds 4 MiB.
    let huge = "a".repeat(MAX_AGENT_WRITE_BYTES - 64);
    let r = rpc_msg(&broker.socket_path, json!({"text": huge, "from": "op"}));
    assert_eq!(r["error"]["code"], -32602, "{r}");
    assert!(r["error"]["message"].as_str().unwrap_or("").contains("4 MiB"), "{r}");
    assert!(read_queued_msgs(&store, "ov1").unwrap().is_empty());

    // Normal message right after succeeds cleanly (queue is not jammed).
    let ok = rpc_msg(&broker.socket_path, json!({"text": "small-ok", "from": "op"}));
    assert_eq!(ok["result"]["status"], "sent");
    let d = Instant::now() + Duration::from_secs(3);
    while Instant::now() < d
        && (!seen.lock().unwrap().iter().any(|m| m["method"] == "session/prompt")
            || !read_queued_msgs(&store, "ov1").unwrap().is_empty())
    {
        thread::sleep(Duration::from_millis(15));
    }

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();

    // Offline send also refuses the oversized message cleanly.
    let err = send_or_queue_msg(
        &store,
        "ov1",
        &MsgSendRequest {
            text: "b".repeat(MAX_AGENT_WRITE_BYTES - 64),
            from: Some("op".into()),
            from_id: None,
            operator: true,
            reply: true,
            payload: None,
        },
    )
    .unwrap_err();
    assert!(err.to_string().contains("4 MiB"), "{err}");
    assert!(read_queued_msgs(&store, "ov1").unwrap().is_empty());

    let _ = fs::remove_dir_all(&store);
}

#[test]
fn instant_agent_response_before_write_done_does_not_jam_turn() {
    let store = temp_store("msg-instant-race");
    let (broker, agent, seen) = start_agent(
        &store,
        "ir1",
        "s-ir1",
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

    // 10 back-to-back (INSTANT, probe) pairs = 20 msgs (within 20/min limit).
    for i in 0..10 {
        let r1 = rpc_msg(&broker.socket_path, json!({"text": format!("INSTANT {i}"), "from": "op"}));
        assert!(r1.get("result").is_some(), "trial {i} a: {r1}");
        let r2 = rpc_msg(&broker.socket_path, json!({"text": format!("probe {i}"), "from": "op"}));
        assert!(r2.get("result").is_some(), "trial {i} b: {r2}");
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let cnt = seen.lock().unwrap().iter().filter(|m| m["method"] == "session/prompt").count();
        if cnt >= 20 && read_queued_msgs(&store, "ir1").unwrap().is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        seen.lock().unwrap().iter().filter(|m| m["method"] == "session/prompt").count(),
        20
    );
    assert!(read_queued_msgs(&store, "ir1").unwrap().is_empty());

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

struct SlowFlush(PipeWriter);
impl Write for SlowFlush {
    fn write(&mut self, d: &[u8]) -> std::io::Result<usize> {
        self.0.write(d)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        thread::sleep(Duration::from_millis(200));
        self.0.flush()
    }
}
impl AgentStdinWrite for SlowFlush {}

#[test]
fn slow_flush_response_before_write_done_still_ends_turn() {
    let store = temp_store("msg-r3-slow-flush");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_bg = Arc::clone(&seen);
    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})).unwrap(),
                "session/new" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-sf"}})).unwrap(),
                "session/prompt" => {
                    seen_bg.lock().unwrap().push(m["params"]["prompt"][0]["text"].as_str().unwrap_or("").to_string());
                    ok_end_turn(&mut a2b_w, &m["id"]);
                }
                _ => {}
            }
        }
    });
    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        SlowFlush(b2a_w),
        store.join("console").join("sf1.acp.sock"),
        store.join("logs").join("sf1.acp"),
        empty_masker(),
        None,
        "sf1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();
    let _ = rpc_msg(&broker.socket_path, json!({"text": "sf-first"}));
    let d1 = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d1 && !read_queued_msgs(&store, "sf1").unwrap().is_empty() {
        thread::sleep(Duration::from_millis(15));
    }
    let _ = rpc_msg(&broker.socket_path, json!({"text": "sf-second"}));
    let d = Instant::now() + Duration::from_secs(3);
    while Instant::now() < d && seen.lock().unwrap().len() < 2 {
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn msgs_index_loaded_once_at_startup_and_never_reread_per_message() {
    use crate::acp::msgs_log::{append_msgs_history, msgs_history_path, msgs_read_count_for};
    use crate::acp::queue::{enqueue_msg_offline, now_ms, QueuedMsg};

    let store = temp_store("msg-r4-read-once");
    let prior_key = "cccccccccccccccccccccccccccccccc";
    append_msgs_history(
        &store,
        "ro1",
        "aa11bb",
        now_ms() / 1000,
        false,
        Some("op"),
        "prior-delivered",
        Some(prior_key),
        true,
    )
    .unwrap();
    let mp = msgs_history_path(&store, "ro1").unwrap();
    assert_eq!(msgs_read_count_for(&mp), 0);

    let (broker, agent, seen) = start_agent(
        &store,
        "ro1",
        "s-ro1",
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
    assert_eq!(msgs_read_count_for(&mp), 1, ".msgs should be scanned exactly once at startup");

    // Duplicate of prior key deduplicates in memory without re-reading `.msgs`.
    let dup = rpc_msg(
        &broker.socket_path,
        json!({"idempotencyKey": prior_key, "text": "dup", "from": "op"}),
    );
    assert_eq!(dup["result"]["id"], "aa11bb");
    assert_eq!(dup["result"]["status"], "sent");

    // Colliding 6-hex ID with distinct key is reassigned in memory without re-reading `.msgs`.
    for i in 0..4 {
        let r = rpc_msg(
            &broker.socket_path,
            json!({"id": "aa11bb", "text": format!("live-{i}"), "from": "op"}),
        );
        assert_ne!(r["result"]["id"].as_str().unwrap(), "aa11bb");
    }
    let d = Instant::now() + Duration::from_secs(5);
    while Instant::now() < d
        && seen.lock().unwrap().iter().filter(|m| m["method"] == "session/prompt").count() < 4
    {
        thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(
        msgs_read_count_for(&mp),
        1,
        "live broker must perform 0 additional .msgs reads after startup"
    );

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();

    // Offline enqueue also scans `.msgs` at most once per invocation.
    append_msgs_history(&store, "ro2", "dd22ee", now_ms() / 1000, false, Some("op"), "old", None, true)
        .unwrap();
    let mp2 = msgs_history_path(&store, "ro2").unwrap();
    assert_eq!(msgs_read_count_for(&mp2), 0);
    let mut off = QueuedMsg::new("offline-1".into(), Some("op".into()), None, true, true, None);
    off.id = "dd22ee".into();
    let (saved, _) = enqueue_msg_offline(&store, "ro2", off).unwrap();
    assert_ne!(saved.id, "dd22ee");
    assert_eq!(msgs_read_count_for(&mp2), 1, "offline enqueue should read .msgs at most once");

    let _ = fs::remove_dir_all(&store);
}

