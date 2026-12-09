//! Integration tests for the durable ACP broker server.

use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rand::rngs::OsRng;
use rand::RngCore;
use serde_json::{json, Value};

use crate::acp::event_log::EventLog;
use crate::acp::protocol::{
    ERR_READ_ONLY_OBSERVER, ERR_SESSION_ALREADY_ACTIVE, ERR_UNSUPPORTED_PROTOCOL_VERSION,
};
use crate::acp::server::{spawn_broker_on_streams, BrokerHandle};
use crate::acp::sock::connect_unix_socket;
use crate::vault::mask::SecretMasker;

struct PipeReader(Arc<Mutex<(Vec<u8>, bool)>>);
struct PipeWriter(Arc<Mutex<(Vec<u8>, bool)>>);

fn pipe_pair() -> (PipeReader, PipeWriter) {
    let shared = Arc::new(Mutex::new((Vec::new(), false)));
    (PipeReader(Arc::clone(&shared)), PipeWriter(shared))
}

impl Read for PipeReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let mut g = self.0.lock().unwrap();
            if !g.0.is_empty() {
                let n = out.len().min(g.0.len());
                out[..n].copy_from_slice(&g.0[..n]);
                g.0.drain(..n);
                return Ok(n);
            }
            if g.1 {
                return Ok(0);
            }
            drop(g);
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Write for PipeWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().0.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for PipeWriter {
    fn drop(&mut self) {
        self.0.lock().unwrap().1 = true;
    }
}

struct TestClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl TestClient {
    fn connect(path: &Path) -> Self {
        let s = connect_unix_socket(path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let writer = s.try_clone().unwrap();
        Self { reader: BufReader::new(s), writer }
    }

    fn send(&mut self, msg: &Value) {
        let s = serde_json::to_string(msg).unwrap();
        self.writer.write_all(s.as_bytes()).unwrap();
        self.writer.write_all(b"\n").unwrap();
        self.writer.flush().unwrap();
    }

    fn recv(&mut self) -> Value {
        let mut line = String::new();
        let n = self.reader.read_line(&mut line).unwrap();
        assert!(n > 0, "unexpected EOF from broker");
        serde_json::from_str(line.trim()).unwrap()
    }

    fn recv_until_id(&mut self, expected_id: i64) -> (Vec<Value>, Value) {
        let mut others = Vec::new();
        loop {
            let msg = self.recv();
            if msg.get("method").is_none() && msg.get("id").and_then(Value::as_i64) == Some(expected_id)
            {
                return (others, msg);
            }
            others.push(msg);
        }
    }
}

fn temp_store(tag: &str) -> PathBuf {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    std::env::temp_dir().join(format!(
        "bm-broker-{tag}-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ))
}

fn spawn_mock_broker(
    store: &Path,
    protocol_version: u32,
    masker: Arc<SecretMasker>,
    captured_mcp: Arc<Mutex<Value>>,
    captured_agent_req_ids: Arc<Mutex<Vec<i64>>>,
) -> (BrokerHandle, thread::JoinHandle<()>) {
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap() == 0 {
                break;
            }
            let msg: Value = serde_json::from_str(line.trim()).unwrap();
            let method = msg["method"].as_str().unwrap_or("");
            let id = msg["id"].clone();
            if let Some(n) = id.as_i64() {
                captured_agent_req_ids.lock().unwrap().push(n);
            }
            match method {
                "initialize" => {
                    writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": protocol_version, "agentCapabilities": {"loadSession": true}}})).unwrap();
                }
                "session/new" => {
                    *captured_mcp.lock().unwrap() = msg["params"]["mcpServers"].clone();
                    writeln!(a2b_w, "{}", json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "sess-mock-1"}})).unwrap();
                }
                "session/prompt" => {
                    let text = msg["params"]["prompt"][0]["text"]
                        .as_str()
                        .unwrap_or("");
                    for update in [
                        json!({"sessionUpdate": "agent_message_chunk", "text": format!("echo:{text} secret=sk-top-secret-999")}),
                        json!({"sessionUpdate": "tool_call", "title": "run_tests", "status": "completed"}),
                        json!({"sessionUpdate": "usage_update", "used": 42, "size": 1000}),
                    ] {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "session/update",
                            "params": {"sessionId": "sess-mock-1", "update": update}
                        });
                        writeln!(a2b_w, "{notif}").unwrap();
                    }
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"stopReason": "end_turn"}
                    });
                    writeln!(a2b_w, "{resp}").unwrap();
                }
                "session/set_mode" => {
                    let resp = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"ok": true}
                    });
                    writeln!(a2b_w, "{resp}").unwrap();
                }
                _ => {}
            }
        }
    });

    let sock = store.join("console").join("b1.acp.sock");
    let log = store.join("logs").join("b1.acp");
    let handle = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        sock,
        log,
        masker,
        "backmux".to_string(),
        "b1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();
    (handle, agent)
}

#[test]
fn broker_updates_event_log_0600_masking_and_replay_safety() {
    let store = temp_store("replay");
    let masker = Arc::new(SecretMasker::from_pairs([("KEY", "sk-top-secret-999")]).unwrap());
    let captured_mcp = Arc::new(Mutex::new(Value::Null));
    let captured_ids = Arc::new(Mutex::new(Vec::new()));

    let (broker, agent) = spawn_mock_broker(
        &store,
        2,
        masker,
        Arc::clone(&captured_mcp),
        Arc::clone(&captured_ids),
    );

    // Verify injected MCP server has absolute path and `"type": "stdio"`.
    let mcp = captured_mcp.lock().unwrap().clone();
    assert_eq!(mcp[0]["type"], "stdio");
    assert_eq!(mcp[0]["name"], "backmux");
    let cmd = mcp[0]["command"].as_str().unwrap();
    assert!(Path::new(cmd).is_absolute(), "command must be absolute: {cmd}");
    assert_eq!(mcp[0]["args"], json!(["mcp", "--session", "b1"]));

    // Controller connects, initializes, resumes, and prompts.
    let mut c1 = TestClient::connect(&broker.socket_path);
    c1.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 2}}));
    let init1 = c1.recv();
    assert_eq!(init1["result"]["protocolVersion"], 2);
    assert_eq!(init1["result"]["_meta"]["backmux"]["role"], "controller");

    c1.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/resume", "params": {"sessionId": "sess-mock-1"}}));
    let (pre_updates, res_resume) = c1.recv_until_id(2);
    assert_eq!(res_resume["result"]["sessionId"], "sess-mock-1");
    assert_eq!(pre_updates.last().unwrap()["params"]["_meta"]["backmux"]["replay_complete"], true);

    c1.send(&json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/prompt",
        "params": {"sessionId": "sess-mock-1", "prompt": [{"type": "text", "text": "hello"}]}
    }));
    let (live_updates, prompt_resp) = c1.recv_until_id(3);
    assert_eq!(prompt_resp["result"]["stopReason"], "end_turn");
    assert_eq!(live_updates.len(), 3);
    let first_text = live_updates[0]["params"]["update"]["text"].as_str().unwrap();
    assert!(first_text.contains("[secret:KEY]"));
    assert!(!first_text.contains("sk-top-secret-999"));

    // Verify event log file mode is 0600 and contains no plaintext secret.
    let mode = fs::metadata(&broker.event_log_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let raw_log = fs::read_to_string(&broker.event_log_path).unwrap();
    assert!(!raw_log.contains("sk-top-secret-999"));
    assert!(raw_log.contains("[secret:KEY]"));

    // Second client joins as observer and receives safe replay + replay_complete.
    let mut obs = TestClient::connect(&broker.socket_path);
    obs.send(&json!({"jsonrpc": "2.0", "id": 10, "method": "initialize", "params": {"protocolVersion": 2}}));
    let obs_init = obs.recv();
    assert_eq!(obs_init["result"]["_meta"]["backmux"]["role"], "observer");

    obs.send(&json!({"jsonrpc": "2.0", "id": 11, "method": "session/resume", "params": {"sessionId": "sess-mock-1"}}));
    let (replayed, obs_resume) = obs.recv_until_id(11);
    assert_eq!(obs_resume["result"]["sessionId"], "sess-mock-1");
    // Must never replay raw JSON-RPC responses or requests (every replayed frame is a notification with no id).
    for frame in &replayed {
        assert!(frame.get("id").is_none(), "replayed frame must not have id: {frame}");
        assert_eq!(frame["method"], "session/update");
    }
    assert_eq!(replayed.len(), 4); // 3 session/updates + 1 replay_complete
    assert_eq!(replayed[0]["params"]["update"]["sessionUpdate"], "agent_message_chunk");
    assert_eq!(replayed[1]["params"]["update"]["sessionUpdate"], "tool_call");
    assert_eq!(replayed[2]["params"]["update"]["sessionUpdate"], "usage_update");
    assert_eq!(replayed[3]["params"]["_meta"]["backmux"]["replay_complete"], true);

    // Partial replay with replayFrom skips earlier seqs.
    let first_seq = replayed[0]["params"]["_meta"]["backmux"]["seq"].as_u64().unwrap();
    let mut obs2 = TestClient::connect(&broker.socket_path);
    obs2.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/resume", "params": {"sessionId": "sess-mock-1", "replayFrom": first_seq}}));
    let (replayed2, _) = obs2.recv_until_id(1);
    assert_eq!(replayed2.len(), 3); // 2 remaining updates + replay_complete

    // Simulate crash-truncated final line in event log and verify EventLog::read_from recovers.
    let mut f = OpenOptions::new().append(true).open(&broker.event_log_path).unwrap();
    f.write_all(b"{\"seq\":999,\"ts_ms\":1,\"dir\":\"a2c\",\"msg\":").unwrap();
    drop(f);
    let recs = EventLog::read_from(&broker.event_log_path, 0).unwrap();
    assert!(!recs.is_empty());
    assert!(recs.iter().all(|r| r.seq != 999));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn controller_observer_rejection_take_control_id_remap_and_errors() {
    let store = temp_store("roles");
    let masker = Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap());
    let captured_mcp = Arc::new(Mutex::new(Value::Null));
    let captured_ids = Arc::new(Mutex::new(Vec::new()));

    let (broker, agent) = spawn_mock_broker(
        &store,
        2,
        masker,
        Arc::clone(&captured_mcp),
        Arc::clone(&captured_ids),
    );

    let mut c1 = TestClient::connect(&broker.socket_path);
    let mut c2 = TestClient::connect(&broker.socket_path);

    // Mismatched protocolVersion returns -32022 with requested & supported.
    c1.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}}));
    let mismatch = c1.recv();
    assert_eq!(mismatch["error"]["code"], ERR_UNSUPPORTED_PROTOCOL_VERSION);
    assert_eq!(mismatch["error"]["data"]["requested"], 1);
    assert_eq!(mismatch["error"]["data"]["supported"], 2);

    // Valid initialize + join for c1 (controller) and c2 (observer).
    c1.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 2}}));
    assert_eq!(c1.recv()["result"]["_meta"]["backmux"]["role"], "controller");
    c1.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/resume", "params": {"sessionId": "sess-mock-1"}}));
    let _ = c1.recv_until_id(2);

    c2.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 2}}));
    assert_eq!(c2.recv()["result"]["_meta"]["backmux"]["role"], "observer");

    // Second client attempting session/new is refused with -31002 + sessionId.
    c2.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": "/tmp"}}));
    let new_err = c2.recv();
    assert_eq!(new_err["error"]["code"], ERR_SESSION_ALREADY_ACTIVE);
    assert_eq!(new_err["error"]["data"]["sessionId"], "sess-mock-1");

    c2.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "session/resume", "params": {"sessionId": "sess-mock-1"}}));
    let _ = c2.recv_until_id(3);

    // Observer rejected with -31001 on prompt, cancel, config change, and permission response.
    c2.send(&json!({"jsonrpc": "2.0", "id": 4, "method": "session/prompt", "params": {"sessionId": "sess-mock-1", "prompt": []}}));
    assert_eq!(c2.recv()["error"]["code"], ERR_READ_ONLY_OBSERVER);

    c2.send(&json!({"jsonrpc": "2.0", "id": 5, "method": "session/set_mode", "params": {"sessionId": "sess-mock-1", "modeId": "code"}}));
    assert_eq!(c2.recv()["error"]["code"], ERR_READ_ONLY_OBSERVER);

    c2.send(&json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "sess-mock-1"}}));
    assert_eq!(c2.recv()["error"]["code"], ERR_READ_ONLY_OBSERVER);

    c2.send(&json!({"jsonrpc": "2.0", "id": 99, "result": {"outcome": {"outcome": "cancelled"}}}));
    assert_eq!(c2.recv()["error"]["code"], ERR_READ_ONLY_OBSERVER);

    // Both clients use id: 1 (first c1 as controller, then c2 after take_control) -> remapped cleanly.
    c1.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/set_mode", "params": {"sessionId": "sess-mock-1", "modeId": "plan"}}));
    let (_, r1) = c1.recv_until_id(1);
    assert_eq!(r1["id"], 1);
    assert_eq!(r1["result"]["ok"], true);

    // Explicit handover via _backmux/take_control.
    c2.send(&json!({"jsonrpc": "2.0", "id": 7, "method": "_backmux/take_control", "params": {}}));
    let (_, tc_resp) = c2.recv_until_id(7);
    assert_eq!(tc_resp["result"]["role"], "controller");

    // c1 is now downgraded to observer and rejected on prompt.
    c1.send(&json!({"jsonrpc": "2.0", "id": 8, "method": "session/prompt", "params": {"sessionId": "sess-mock-1", "prompt": []}}));
    let (c1_notifs, c1_err) = c1.recv_until_id(8);
    assert_eq!(c1_err["error"]["code"], ERR_READ_ONLY_OBSERVER);
    assert!(c1_notifs.iter().any(|n| n["params"]["_meta"]["backmux"]["event"]["type"] == "controller_changed"));

    // c2 uses id: 1 as the new controller.
    c2.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/set_mode", "params": {"sessionId": "sess-mock-1", "modeId": "code"}}));
    let (_, r2) = c2.recv_until_id(1);
    assert_eq!(r2["id"], 1);
    assert_eq!(r2["result"]["ok"], true);

    // Agent saw distinct remapped request IDs (not duplicate 1s).
    let ids = captured_ids.lock().unwrap().clone();
    let unique: std::collections::HashSet<i64> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "agent request IDs must be unique: {ids:?}");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn pending_permission_queued_without_controller_and_replayed_as_answered() {
    let store = temp_store("perm");
    let masker = Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap());
    let (b2a_r, b2a_w) = pipe_pair();
    let (a2b_r, mut a2b_w) = pipe_pair();

    let captured_perm_resp = Arc::new(Mutex::new(Value::Null));
    let perm_clone = Arc::clone(&captured_perm_resp);

    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(b2a_r);
        let mut line = String::new();

        // Handle initialize + session/new.
        for _ in 0..2 {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let msg: Value = serde_json::from_str(line.trim()).unwrap();
            let id = msg["id"].clone();
            let resp = if msg["method"] == "initialize" {
                json!({"jsonrpc": "2.0", "id": id, "result": {"protocolVersion": 1, "agentCapabilities": {}}})
            } else {
                json!({"jsonrpc": "2.0", "id": id, "result": {"sessionId": "sess-perm"}})
            };
            writeln!(a2b_w, "{resp}").unwrap();
        }

        // Immediately send a permission request while NO controller is connected.
        let preq = json!({
            "jsonrpc": "2.0",
            "id": 777,
            "method": "session/request_permission",
            "params": {
                "sessionId": "sess-perm",
                "toolCall": {"title": "deploy_prod"},
                "options": [
                    {"optionId": "allow-once", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
                ]
            }
        });
        writeln!(a2b_w, "{preq}").unwrap();

        // Wait for controller's answer (must carry original agent id 777).
        line.clear();
        if reader.read_line(&mut line).unwrap() > 0 {
            let resp: Value = serde_json::from_str(line.trim()).unwrap();
            *perm_clone.lock().unwrap() = resp;
        }
    });

    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join("p1.acp.sock"),
        store.join("logs").join("p1.acp"),
        masker,
        "backmux".to_string(),
        "p1".to_string(),
        "/tmp".to_string(),
    )
    .unwrap();

    // Give agent a moment to queue the permission request with no controller attached.
    thread::sleep(Duration::from_millis(40));
    assert!(captured_perm_resp.lock().unwrap().is_null(), "must never auto-approve");

    // Controller attaches and joins via session/load (v1).
    let mut ctrl = TestClient::connect(&broker.socket_path);
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}}));
    let _ = ctrl.recv();
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/load", "params": {"sessionId": "sess-perm"}}));
    let (_, load_resp) = ctrl.recv_until_id(2);
    assert_eq!(load_resp["result"]["sessionId"], "sess-perm");

    // Queued permission arrives as a NEW request with broker-assigned ID (not 777).
    let perm_req = ctrl.recv();
    assert_eq!(perm_req["method"], "session/request_permission");
    assert_eq!(perm_req["params"]["toolCall"]["title"], "deploy_prod");
    let broker_perm_id = perm_req["id"].clone();
    assert_ne!(broker_perm_id, json!(777));

    // Controller answers it.
    ctrl.send(&json!({
        "jsonrpc": "2.0",
        "id": broker_perm_id,
        "result": {"outcome": {"outcome": "selected", "optionId": "allow-once"}}
    }));

    // Wait for agent to receive the remapped response with id: 777.
    agent.join().unwrap();
    let got = captured_perm_resp.lock().unwrap().clone();
    assert_eq!(got["id"], 777);
    assert_eq!(got["result"]["outcome"]["optionId"], "allow-once");

    // Later observer connects and sees `permission_answered` in replay (never raw request).
    let mut obs = TestClient::connect(&broker.socket_path);
    obs.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "session/load", "params": {"sessionId": "sess-perm"}}));
    let (replayed, _) = obs.recv_until_id(1);
    assert!(replayed.iter().all(|m| m.get("id").is_none()));
    assert!(replayed.iter().any(|m| {
        m["params"]["_meta"]["backmux"]["event"]["type"] == "permission_answered"
            && m["params"]["_meta"]["backmux"]["event"]["toolCall"]["title"] == "deploy_prod"
            && m["params"]["_meta"]["backmux"]["event"]["outcome"]["optionId"] == "allow-once"
    }));

    broker.shutdown_and_join().unwrap();
    let _ = fs::remove_dir_all(&store);
}
