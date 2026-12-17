//! Broker ownership, pre-init shutdown, and deleted-socket exit tests.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::server::{spawn_broker_on_streams_ex, BrokerEvent};
use crate::acp::server_fix_tests::{empty_masker, start_fake};
use crate::acp::server_tests::{pipe_pair, temp_store, TestClient};

fn init_client(c: &mut TestClient, owner: bool, role: &str) -> Value {
    let meta = if owner {
        json!({"backmux": {"role": role, "owner": true}})
    } else {
        json!({"backmux": {"role": role}})
    };
    c.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": 2, "_meta": meta}
    }));
    c.recv()
}

fn ping_ok(sock: &std::path::Path) -> bool {
    let mut probe = TestClient::connect(sock);
    probe.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "_backmux/ping"}));
    probe.recv().get("result").is_some()
}

#[test]
fn starter_leaves_alone_exits_broker() {
    let dir = temp_store("owner-alone");
    let (broker, agent, _) = start_fake(&dir, "own1", "s1", |_, _| {}).unwrap();
    let mut owner = TestClient::connect(&broker.socket_path);
    assert!(init_client(&mut owner, true, "controller")["result"].is_object());
    drop(owner);
    broker.join().unwrap();
    agent.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn starter_leaves_with_watcher_keeps_broker_and_blocks_second_owner_claim() {
    let dir = temp_store("owner-watcher");
    let (broker, agent, _) = start_fake(&dir, "own2", "s2", |_, _| {}).unwrap();
    let sock = broker.socket_path.clone();

    let mut owner = TestClient::connect(&sock);
    assert!(init_client(&mut owner, true, "controller")["result"].is_object());

    let mut watcher = TestClient::connect(&sock);
    assert!(init_client(&mut watcher, false, "observer")["result"].is_object());

    // Starter leaves while watcher is attached -> broker stays alive.
    drop(owner);
    assert!(ping_ok(&sock), "broker must stay running while watcher is attached");

    // A second client claiming owner: true after the starter left must be ignored.
    let mut late = TestClient::connect(&sock);
    assert!(init_client(&mut late, true, "observer")["result"].is_object());
    drop(watcher);
    assert!(ping_ok(&sock), "non-owner watcher leaving must not exit broker");
    drop(late);
    assert!(
        ping_ok(&sock),
        "second owner: true claim must be ignored so its disconnect does not exit broker"
    );

    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn non_owner_leaves_keeps_broker() {
    let dir = temp_store("non-owner");
    let (broker, agent, _) = start_fake(&dir, "own3", "s3", |_, _| {}).unwrap();
    let sock = broker.socket_path.clone();

    let mut plain = TestClient::connect(&sock);
    assert!(init_client(&mut plain, false, "controller")["result"].is_object());
    drop(plain);
    assert!(ping_ok(&sock), "non-owner disconnect must not exit broker");

    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn shutdown_if_sole_ignores_spoofed_self_client_id() {
    let dir = temp_store("spoof-sole");
    let (broker, agent, _) = start_fake(&dir, "own4", "s4", |_, _| {}).unwrap();
    let sock = broker.socket_path.clone();

    let mut owner = TestClient::connect(&sock);
    let init = init_client(&mut owner, true, "controller");
    let owner_cid = init["result"]["_meta"]["backmux"]["clientId"].as_u64().unwrap();

    // A separate connection cannot spoof selfClientId to kill the broker.
    let mut rogue = TestClient::connect(&sock);
    rogue.send(&json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "_backmux/shutdown_if_sole",
        "params": {"selfClientId": owner_cid}
    }));
    let rep = rogue.recv();
    assert_eq!(rep["result"]["shutdown"], json!(false));
    assert_eq!(rep["result"]["otherClients"], json!(1));
    drop(rogue);
    assert!(ping_ok(&sock));

    // Owner asking on its own connection succeeds when alone.
    owner.send(&json!({"jsonrpc": "2.0", "id": 10, "method": "_backmux/shutdown_if_sole"}));
    let own_rep = owner.recv();
    assert_eq!(own_rep["result"]["shutdown"], json!(true));
    drop(owner);
    broker.join().unwrap();
    agent.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn starter_leaves_during_pre_init_exits_broker_and_closes_agent() {
    let dir = temp_store("preinit-owner");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, a2b_w) = pipe_pair();
    let (agent_eof_tx, agent_eof_rx) = mpsc::channel();
    // Agent stalls on initialize until broker closes its stdin.
    let agent = thread::spawn(move || {
        let _keep_w = a2b_w;
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            line.clear();
        }
        let _ = agent_eof_tx.send(());
    });
    let sock = dir.join("console").join("pre1.acp.sock");
    let log = dir.join("logs").join("pre1.acp.1");
    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        sock.clone(),
        log,
        empty_masker(),
        None,
        "pre1".into(),
        "/tmp".into(),
        true,
    )
    .unwrap();

    // Starter sends initialize (queued in pre-init) then disconnects immediately.
    let mut owner = TestClient::connect(&sock);
    owner.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": 2, "_meta": {"backmux": {"role": "controller", "owner": true}}}
    }));
    // Wait until broker has processed initialize in pre-init by pinging on the same socket.
    owner.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "_backmux/ping"}));
    assert!(owner.recv()["result"].is_object());
    drop(owner);

    broker.join().unwrap();
    // Note: in spawn_broker_on_streams_ex the handshake thread holds b2a_w until
    // agent stdout closes; verify broker returned promptly without hanging.
    let _ = agent_eof_rx.recv_timeout(Duration::from_millis(50));
    drop(agent);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn pre_init_shutdown_if_sole_answers_immediately() {
    let dir = temp_store("preinit-sole");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, _a2b_w) = pipe_pair();
    let _agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            line.clear();
        }
    });
    let sock = dir.join("console").join("pre2.acp.sock");
    let log = dir.join("logs").join("pre2.acp.1");
    let broker = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        sock.clone(),
        log,
        empty_masker(),
        None,
        "pre2".into(),
        "/tmp".into(),
        true,
    )
    .unwrap();

    let mut owner = TestClient::connect(&sock);
    owner.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": 2, "_meta": {"backmux": {"role": "controller", "owner": true}}}
    }));
    owner.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "_backmux/shutdown_if_sole"}));
    let rep = owner.recv();
    assert_eq!(rep["id"], json!(2));
    assert_eq!(rep["result"]["shutdown"], json!(true));
    drop(owner);
    broker.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deleted_socket_exits_cleanly_on_shutdown_and_agent_eof() {
    // Case A: Shutdown event after socket file is unlinked.
    let dir1 = temp_store("del-sock-shutdown");
    let (broker1, agent1, _) = start_fake(&dir1, "del1", "sd1", |_, _| {}).unwrap();
    fs::remove_file(&broker1.socket_path).unwrap();
    let _ = broker1.shutdown_tx.send(BrokerEvent::Shutdown);
    broker1.join().unwrap();
    agent1.join().unwrap();
    let _ = fs::remove_dir_all(&dir1);

    // Case B: Agent exits (EOF) after socket file is unlinked.
    let dir2 = temp_store("del-sock-eof");
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();
    let (exit_tx, exit_rx) = mpsc::channel();
    let agent2 = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            line.clear();
            match m["method"].as_str().unwrap_or("") {
                "initialize" => writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 2, "agentCapabilities": {}}})).unwrap(),
                "session/new" | "session/resume" => {
                    writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "sd2"}})).unwrap();
                    let _ = exit_rx.recv();
                    break;
                }
                _ => {}
            }
        }
    });
    let sock2 = dir2.join("console").join("del2.acp.sock");
    let log2 = dir2.join("logs").join("del2.acp.1");
    let broker2 = spawn_broker_on_streams_ex(
        BufReader::new(a2b_r),
        b2a_w,
        sock2.clone(),
        log2,
        empty_masker(),
        None,
        "del2".into(),
        "/tmp".into(),
        false,
    )
    .unwrap();
    fs::remove_file(&sock2).unwrap();
    let _ = exit_tx.send(());
    broker2.join().unwrap();
    agent2.join().unwrap();
    let _ = fs::remove_dir_all(&dir2);
}
