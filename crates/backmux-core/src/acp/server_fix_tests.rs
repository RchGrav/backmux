//! Broker tests for shutdown with a stalled client, paced replay, the
//! one-broker-per-id lock, liveness probes, client removal events, and a late
//! answer from a controller that lost control.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::acp::client::AcpError;
use crate::acp::server::{spawn_broker_on_streams, BrokerHandle};
use crate::acp::server_tests::{pipe_pair, temp_store, PipeWriter, TestClient};
use crate::vault::mask::SecretMasker;

pub(crate) fn empty_masker() -> Arc<SecretMasker> {
    Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap())
}

pub(crate) fn update(sid: &str, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "text": text}}})
}

/// A broker, its fake agent's thread, and every message the agent received.
pub(crate) type FakeBroker = (BrokerHandle, thread::JoinHandle<()>, Arc<Mutex<Vec<Value>>>);

/// Starts a broker over a fake v2 agent. The agent answers `initialize` and
/// `session/new` / `session/resume` (session `sid`), records every message it receives, and
/// passes all other messages to `on_msg`.
pub(crate) fn start_fake(
    store: &Path,
    id: &str,
    sid: &'static str,
    on_msg: impl FnMut(&Value, &mut PipeWriter) + Send + 'static,
) -> Result<FakeBroker, AcpError> {
    start_with_init(store, id, sid, json!({"protocolVersion": 2, "agentCapabilities": {}}), on_msg)
}

pub(crate) fn start_with_init(
    store: &Path,
    id: &str,
    sid: &'static str,
    init: Value,
    mut on_msg: impl FnMut(&Value, &mut PipeWriter) + Send + 'static,
) -> Result<FakeBroker, AcpError> {
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_agent = Arc::clone(&seen);
    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            seen_agent.lock().unwrap().push(m.clone());
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": init})).unwrap(),
                "session/new" | "session/resume" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": sid}})).unwrap(),
                _ => on_msg(&m, &mut a2b_w),
            }
        }
    });
    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join(format!("{id}.acp.sock")),
        store.join("logs").join(format!("{id}.acp")),
        empty_masker(),
        Some("backmux".to_string()),
        id.to_string(),
        "/tmp".to_string(),
    )?;
    Ok((broker, agent, seen))
}

pub(crate) fn join(c: &mut TestClient, id: i64, sid: &str) -> (Vec<Value>, Value) {
    c.send(&json!({"jsonrpc": "2.0", "id": id, "method": "session/resume", "params": {"sessionId": sid}}));
    c.recv_until_id(id)
}

pub(crate) fn client_id(c: &mut TestClient) -> u64 {
    c.send(&json!({"jsonrpc": "2.0", "id": 100, "method": "initialize", "params": {"protocolVersion": 2}}));
    let (_, resp) = c.recv_until_id(100);
    resp["result"]["_meta"]["backmux"]["clientId"].as_u64().unwrap()
}

pub(crate) fn is_event(m: &Value, kind: &str) -> bool {
    m["method"] == "_backmux/event" && m["params"]["event"]["type"] == kind
}

/// Answers each `session/prompt` with `chunks` updates of `size` bytes.
fn flood(sid: &'static str, chunks: usize, size: usize) -> impl FnMut(&Value, &mut PipeWriter) + Send {
    move |m, w| {
        if m["method"] == "session/prompt" {
            let blob = "x".repeat(size);
            for i in 0..chunks {
                writeln!(w, "{}", json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": {"sessionUpdate": "agent_message_chunk", "i": i, "text": blob}}})).unwrap();
            }
            writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})).unwrap();
        }
    }
}

fn prompt(c: &mut TestClient, id: i64, sid: &str) -> Vec<Value> {
    c.send(&json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": {"sessionId": sid, "prompt": []}}));
    c.recv_until_id(id).0
}

#[test]
fn client_that_never_reads_does_not_block_shutdown() {
    let store = temp_store("stall");
    let (broker, agent, _) = start_fake(&store, "st1", "s-st", flood("s-st", 16, 128 * 1024)).unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-st");
    let mut stalled = TestClient::connect(&broker.socket_path);
    join(&mut stalled, 1, "s-st");
    // 2 MiB: below the 4 MiB queue limit, above the socket buffer.
    prompt(&mut ctrl, 2, "s-st");
    let started = Instant::now();
    broker.shutdown_and_join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(4), "shutdown took {:?}", started.elapsed());
    drop(stalled);
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn replay_over_4mib_streams_fully_and_live_message_follows_once() {
    let store = temp_store("bigreplay");
    let mut prompts = 0;
    let mut big = flood("s-big", 48, 128 * 1024);
    let (broker, agent, _) = start_fake(&store, "bg1", "s-big", move |m, w| {
        if m["method"] != "session/prompt" {
            return;
        }
        prompts += 1;
        if prompts == 1 {
            big(m, w);
        } else {
            writeln!(w, "{}", update("s-big", "live-1")).unwrap();
            writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})).unwrap();
        }
    })
    .unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-big");
    prompt(&mut ctrl, 2, "s-big");

    // The joiner asks for a 6 MiB replay and does not read while a live
    // update is produced.
    let mut joiner = TestClient::connect(&broker.socket_path);
    joiner.send(&json!({"jsonrpc": "2.0", "id": 7, "method": "session/resume", "params": {"sessionId": "s-big"}}));
    thread::sleep(Duration::from_millis(150));
    prompt(&mut ctrl, 3, "s-big");

    let (replayed, resp) = joiner.recv_until_id(7);
    assert_eq!(resp["result"]["sessionId"], "s-big");
    let chunks: Vec<u64> = replayed
        .iter()
        .filter_map(|m| m["params"]["update"]["i"].as_u64())
        .collect();
    assert_eq!(chunks, (0..48).collect::<Vec<u64>>(), "every chunk once, in order");
    assert!(replayed.iter().all(|m| m["params"]["update"]["text"] != "live-1"));
    assert_eq!(replayed.last().unwrap()["params"]["_meta"]["backmux"]["replay_complete"], true);
    let mut live = 0;
    loop {
        let m = joiner.recv();
        if m["params"]["update"]["text"] == "live-1" {
            live += 1;
            assert!(m["params"]["_meta"]["backmux"]["replayed"].is_null());
            break;
        }
    }
    assert_eq!(live, 1);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn second_broker_on_the_same_id_is_refused() {
    let store = temp_store("lock");
    let (first, agent1, _) = start_fake(&store, "lk1", "s-lk", |_, _| {}).unwrap();
    let err = start_fake(&store, "lk1", "s-lk", |_, _| {}).err().expect("second broker must be refused");
    assert_eq!(err.to_string(), "error: broker lk1 is already running");
    // The first broker still serves its socket.
    let mut c = TestClient::connect(&first.socket_path);
    c.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "_backmux/ping"}));
    assert_eq!(c.recv()["id"], 1);
    first.shutdown_and_join().unwrap();
    let _ = agent1.join();
    // Its lock is released when it ends.
    let (again, agent2, _) = start_fake(&store, "lk1", "s-lk", |_, _| {}).unwrap();
    again.shutdown_and_join().unwrap();
    let _ = agent2.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn probe_and_ping_do_not_take_the_controller_slot() {
    let store = temp_store("probe");
    let (broker, agent, _) = start_fake(&store, "pr1", "s-pr", |_, _| {}).unwrap();
    // A probe that connects and closes, and a client that only pings.
    drop(TestClient::connect(&broker.socket_path));
    let mut pinger = TestClient::connect(&broker.socket_path);
    pinger.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "_backmux/ping"}));
    assert_eq!(pinger.recv()["result"], json!({}));
    thread::sleep(Duration::from_millis(50));

    let mut c = TestClient::connect(&broker.socket_path);
    c.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 2}}));
    assert_eq!(c.recv()["result"]["_meta"]["backmux"]["role"], "controller");
    let (replayed, _) = join(&mut c, 2, "s-pr");
    assert!(!replayed.iter().any(|m| is_event(m, "controller_changed")), "{replayed:?}");
    drop(pinger);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn overflowed_controller_records_controller_changed() {
    let store = temp_store("ctlovf");
    let (broker, agent, _) = start_fake(&store, "co1", "s-co", flood("s-co", 48, 128 * 1024)).unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    let ctrl_id = client_id(&mut ctrl);
    join(&mut ctrl, 1, "s-co");
    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-co");
    // The controller sends a prompt and stops reading.
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-co", "prompt": []}}));
    let mut overflow = false;
    loop {
        let m = obs.recv();
        if is_event(&m, "client_overflow") && m["params"]["event"]["clientId"] == ctrl_id {
            overflow = true;
        }
        if is_event(&m, "controller_changed") {
            assert!(overflow, "client_overflow comes first");
            assert!(m["params"]["event"]["controller"].is_null());
            assert_eq!(m["params"]["event"]["previous"], ctrl_id);
            break;
        }
    }
    drop(ctrl);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn failed_write_is_reported_as_client_closed() {
    let store = temp_store("wrerr");
    let (broker, agent, _) = start_fake(&store, "we1", "s-we", |m, w| {
        if m["method"] == "session/prompt" {
            writeln!(w, "{}", update("s-we", "tick")).unwrap();
            writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})).unwrap();
        }
    })
    .unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-we");
    let mut obs = TestClient::connect(&broker.socket_path);
    let obs_id = client_id(&mut obs);
    join(&mut obs, 1, "s-we");
    // The observer stops receiving: the broker's next write to it fails.
    obs.writer.shutdown(Shutdown::Read).unwrap();
    let mut closed = None;
    for n in 0..50 {
        let seen = prompt(&mut ctrl, 10 + n, "s-we");
        closed = seen.into_iter().find(|m| is_event(m, "client_closed") || is_event(m, "client_overflow"));
        if closed.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let ev = closed.expect("an event for the failed client");
    assert_eq!(ev["params"]["event"]["type"], "client_closed");
    assert_eq!(ev["params"]["event"]["clientId"], obs_id);
    drop(obs);
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

fn server_config(store: &Path, command: &str) -> crate::acp::server::AcpServerConfig {
    crate::acp::server::AcpServerConfig {
        id: "fail1".to_string(),
        store_dir: store.to_path_buf(),
        backmux_bin: None,
        host: None,
        cwd: None,
        harness: None,
        role: None,
        command: vec![command.to_string()],
        policy: crate::acp::policy::BrokerPolicy::Ask,
        sandbox: None,
        sandbox_policy_name: None,
        sandbox_spawn: None,
    }
}

#[test]
fn failed_start_removes_the_socket_and_releases_the_lock() {
    let store = temp_store("failstart");
    let sock: PathBuf = store.join("console").join("fail1.acp.sock");

    // The harness cannot be spawned.
    let cfg = server_config(&store, "/nonexistent/backmux-test-agent");
    assert!(crate::acp::server::run_acp_server(&cfg, None).is_err());
    assert!(!sock.exists(), "socket file left after a failed spawn");
    drop(crate::acp::sock::lock_broker(&sock, "fail1").expect("lock released"));

    // The event log cannot be opened: `logs` is a file.
    fs::remove_dir_all(store.join("logs")).unwrap();
    fs::write(store.join("logs"), b"").unwrap();
    let cfg = server_config(&store, "true");
    assert!(crate::acp::server::run_acp_server(&cfg, None).is_err());
    assert!(!sock.exists(), "socket file left after a failed log open");
    drop(crate::acp::sock::lock_broker(&sock, "fail1").expect("lock released"));
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn late_answer_from_previous_controller_is_refused() {
    let store = temp_store("late");
    let (broker, agent, seen) = start_fake(&store, "la1", "s-la", |m, w| {
        if m["method"] == "session/prompt" {
            writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": 900, "method": "session/request_permission", "params": {"sessionId": "s-la", "toolCall": {"title": "edit"}, "options": [{"optionId": "ok", "name": "Allow", "kind": "allow_once"}]}})).unwrap();
        }
    })
    .unwrap();
    let mut a = TestClient::connect(&broker.socket_path);
    join(&mut a, 1, "s-la");
    a.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-la", "prompt": []}}));
    let req_a = loop {
        let m = a.recv();
        if m["method"] == "session/request_permission" {
            break m;
        }
    };

    let mut b = TestClient::connect(&broker.socket_path);
    join(&mut b, 1, "s-la");
    b.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "_backmux/take_control"}));
    let _ = b.recv_until_id(2);
    let req_b = loop {
        let m = b.recv();
        if m["method"] == "session/request_permission" {
            break m;
        }
    };

    // A answers after losing control: refused as read-only.
    let pick = json!({"outcome": {"outcome": "selected", "optionId": "ok"}});
    a.send(&json!({"jsonrpc": "2.0", "id": req_a["id"], "result": pick}));
    let (_, refused) = a.recv_until_id(req_a["id"].as_i64().unwrap());
    assert_eq!(refused["error"]["code"], crate::acp::protocol::ERR_READ_ONLY_OBSERVER);
    b.send(&json!({"jsonrpc": "2.0", "id": req_b["id"], "result": {"outcome": {"outcome": "selected", "optionId": "ok"}, "by": "b"}}));

    let answers = || -> Vec<Value> {
        seen.lock().unwrap().iter().filter(|m| m["id"] == 900 && m.get("method").is_none()).cloned().collect()
    };
    let deadline = Instant::now() + Duration::from_secs(3);
    while answers().is_empty() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(100));
    let got = answers();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["result"]["by"], "b");
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}
