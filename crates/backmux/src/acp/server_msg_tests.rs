//! Broker tests for `_backmux/msg` delivery, durable queueing across restarts,
//! queue-full rejection, v2 concurrency + idempotencyKey, and secret masking.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::event_log::{segment_path, EventLog};
use crate::acp::msg_client::{send_or_queue_msg, MsgSendOutcome, MsgSendRequest};
use crate::acp::protocol::ERR_MSG_QUEUE_FULL;
use crate::acp::queue::{
    enqueue_msg, msgs_history_path, queue_path, read_queued_msgs, QueuedMsg, MAX_QUEUE_LEN,
};
use crate::acp::server::{spawn_broker_on_streams, BrokerHandle};
use crate::acp::server_fix_tests::{is_event, join, update};
use crate::acp::server_policy_tests::perm_request;
use crate::acp::server_tests::{pipe_pair, temp_store, PipeWriter, TestClient};
use crate::vault::mask::SecretMasker;

pub(crate) fn empty_masker() -> Arc<SecretMasker> {
    Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap())
}

pub(crate) fn is_user_chunk(m: &Value) -> bool {
    m["method"] == "session/update" && m["params"]["update"]["sessionUpdate"] == "user_message_chunk"
}

pub(crate) fn chunk_text(m: &Value) -> &str {
    m["params"]["update"]["content"]["text"].as_str().unwrap_or("")
}

pub(crate) fn recv_until(c: &mut TestClient, pred: impl Fn(&Value) -> bool) -> (Vec<Value>, Value) {
    let mut before = Vec::new();
    loop {
        let m = c.recv();
        if pred(&m) {
            return (before, m);
        }
        before.push(m);
    }
}

pub(crate) fn ok_end_turn(w: &mut PipeWriter, id: &Value) {
    writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": "end_turn"}})).unwrap();
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_agent(
    store: &Path,
    id: &str,
    sid: &'static str,
    proto: u32,
    caps: Value,
    masker: Arc<SecretMasker>,
    backmux_bin: Option<String>,
    on_msg: impl FnMut(&Value, &mut PipeWriter) -> bool + Send + 'static,
) -> (BrokerHandle, thread::JoinHandle<()>, Arc<Mutex<Vec<Value>>>) {
    start_agent_with_init(store, id, sid, json!({"protocolVersion": proto, "agentCapabilities": caps}),
        masker, backmux_bin, on_msg)
}

fn start_agent_with_init(
    store: &Path,
    id: &str,
    sid: &'static str,
    init: Value,
    masker: Arc<SecretMasker>,
    backmux_bin: Option<String>,
    mut on_msg: impl FnMut(&Value, &mut PipeWriter) -> bool + Send + 'static,
) -> (BrokerHandle, thread::JoinHandle<()>, Arc<Mutex<Vec<Value>>>) {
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
                "initialize" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": init})
                ).unwrap(),
                "session/new" | "session/resume" | "session/load" => writeln!(
                    a2b_w,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": sid}})
                ).unwrap(),
                _ => if !on_msg(&m, &mut a2b_w) { break; },
            }
        }
    });
    let broker = spawn_broker_on_streams(
        BufReader::new(a2b_r),
        b2a_w,
        store.join("console").join(format!("{id}.acp.sock")),
        store.join("logs").join(format!("{id}.acp")),
        masker,
        backmux_bin,
        id.to_string(),
        "/tmp".to_string(),
    ).unwrap();
    (broker, agent, seen)
}

pub(crate) fn rpc_msg(sock: &Path, params: Value) -> Value {
    let mut c = TestClient::connect(sock);
    c.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "_backmux/msg", "params": params}));
    c.recv_until_id(1).1
}

#[test]
fn idle_v1_delivers_to_all_clients_without_stealing_controller() {
    let store = temp_store("msg-idle-v1");
    fs::create_dir_all(&store).unwrap();
    fs::write(store.join("m1.json"), r#"{"id":"m1","name":"agent-r"}"#).unwrap();
    let (broker, agent, seen) = start_agent(
        &store, "m1", "s-m1", 1, json!({}), empty_masker(), Some("/usr/bin/backmux".into()),
        |m, w| {
            if m["method"] == "session/prompt" {
                writeln!(w, "{}", update("s-m1", "got it")).unwrap();
                ok_end_turn(w, &m["id"]);
            }
            true
        },
    );
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-m1");
    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-m1");

    let resp = rpc_msg(&broker.socket_path, json!({
        "text": "check status", "from": "lead", "fromId": "a0123456789b",
        "operator": false, "reply": true, "payload": {"ticket": 42}
    }));
    let msg_id = resp["result"]["id"].as_str().unwrap();
    assert_eq!(msg_id.len(), 6);
    assert_eq!(resp["result"]["status"], "sent");

    for client in [&mut ctrl, &mut obs] {
        let (before, _) = recv_until(client, |m| is_event(m, "turn_ended"));
        assert!(!before.iter().any(|m| is_event(m, "controller_changed")), "{before:?}");
        let uc = before.iter().find(|m| is_user_chunk(m)).expect("user_message_chunk");
        assert!(chunk_text(uc).contains(&format!("[msg from lead to agent-r; {msg_id} direct; reply: backmux msg lead \"...\"] check status")));
        assert_eq!(uc["params"]["_meta"]["backmux"]["msg"]["id"], msg_id);
        assert!(before.iter().any(|m| is_event(m, "turn_started")));
    }

    ctrl.send(&json!({"jsonrpc": "2.0", "id": 9, "method": "session/prompt", "params": {"sessionId": "s-m1", "prompt": [{"type": "text", "text": "still ctrl"}]}}));
    assert_eq!(ctrl.recv_until_id(9).1["result"]["stopReason"], "end_turn");

    let prompts: Vec<Value> = seen.lock().unwrap().iter().filter(|m| m["method"] == "session/prompt").cloned().collect();
    assert_eq!(prompts[0]["params"]["_meta"]["backmux"]["msg"]["payload"]["ticket"], 42);
    assert!(prompts[0]["params"].get("idempotencyKey").is_none());
    assert!(fs::read_to_string(msgs_history_path(&store, "m1").unwrap()).unwrap().starts_with(msg_id));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn busy_v1_queues_on_disk_and_drains_fifo_after_turn_ends() {
    let store = temp_store("msg-busy-v1");
    let (release, ready) = mpsc::channel();

    let (broker, agent, seen) = start_agent(
        &store, "q1", "s-q1", 1, json!({}), empty_masker(), Some("/usr/bin/backmux".into()),
        move |m, w| {
            if m["method"] == "session/prompt" {
                if m["params"]["prompt"][0]["text"] == "hold" {
                    ready.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                ok_end_turn(w, &m["id"]);
            }
            true
        },
    );
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-q1");
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-q1", "prompt": [{"type": "text", "text": "hold"}]}}));
    recv_until(&mut ctrl, |m| is_event(m, "turn_started"));

    let r1 = rpc_msg(&broker.socket_path, json!({"text": "first", "from": "a"}));
    let r2 = rpc_msg(&broker.socket_path, json!({"text": "second", "from": "b"}));
    assert_eq!((&r1["result"]["status"], &r1["result"]["position"]), (&json!("queued"), &json!(1)));
    assert_eq!((&r2["result"]["status"], &r2["result"]["position"]), (&json!("queued"), &json!(2)));
    assert_eq!(read_queued_msgs(&store, "q1").unwrap().len(), 2);

    release.send(()).unwrap();
    for _ in 0..3 {
        recv_until(&mut ctrl, |m| is_event(m, "turn_ended"));
    }
    let delivered: Vec<String> = seen.lock().unwrap().iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(delivered.len(), 3, "{delivered:?}");
    assert!(delivered[0] == "hold" && delivered[1].ends_with(" first") && delivered[2].ends_with(" second"));
    assert!(read_queued_msgs(&store, "q1").unwrap().is_empty());

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn queued_messages_survive_agent_exit_and_deliver_on_restart() {
    let store = temp_store("msg-restart");
    let (hold_exit, ready) = mpsc::channel();
    let (broker1, agent1, _) = start_agent(
        &store, "rs1", "s-rs1", 1, json!({"loadSession": true}), empty_masker(), Some("/usr/bin/backmux".into()),
        move |m, _| {
            if m["method"] == "session/prompt" {
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                return false;
            }
            true
        },
    );
    let mut ctrl = TestClient::connect(&broker1.socket_path);
    join(&mut ctrl, 1, "s-rs1");
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-rs1", "prompt": [{"type": "text", "text": "crash"}]}}));
    recv_until(&mut ctrl, |m| is_event(m, "turn_started"));

    assert_eq!(rpc_msg(&broker1.socket_path, json!({"text": "after-restart-1", "from": "op"}))["result"]["status"], "queued");
    assert_eq!(rpc_msg(&broker1.socket_path, json!({"text": "after-restart-2", "from": "op"}))["result"]["status"], "queued");

    hold_exit.send(()).unwrap();
    broker1.join().unwrap();
    let _ = agent1.join();

    let offline = send_or_queue_msg(&store, "rs1", &MsgSendRequest {
        text: "while-down-3".into(), from: Some("op".into()), from_id: None, operator: true, reply: true, payload: None,
    }).unwrap();
    assert!(matches!(offline, MsgSendOutcome::QueuedBrokerDown { position: 3, .. }));
    assert_eq!(read_queued_msgs(&store, "rs1").unwrap().len(), 3);

    let (done, confirmed) = mpsc::channel();
    let (broker2, agent2, seen2) = start_agent(
        &store, "rs1", "s-rs1", 1, json!({"loadSession": true}), empty_masker(), Some("/usr/bin/backmux".into()),
        move |m, w| {
            if m["method"] == "session/prompt" {
                ok_end_turn(w, &m["id"]);
                if m["params"]["prompt"][0]["text"].as_str().unwrap().ends_with(" while-down-3") {
                    confirm_after_replies(w, "s-rs1");
                }
            } else if m["id"] == 901 {
                done.send(()).unwrap();
            }
            true
        },
    );
    confirmed.recv_timeout(Duration::from_secs(5)).unwrap();
    let texts: Vec<String> = seen2.lock().unwrap().iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(texts[0].ends_with(" after-restart-1") && texts[1].ends_with(" after-restart-2") && texts[2].ends_with(" while-down-3"));
    assert!(read_queued_msgs(&store, "rs1").unwrap().is_empty());

    broker2.shutdown_and_join().unwrap();
    let _ = agent2.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn queue_full_at_64_refuses_with_error() {
    let store = temp_store("msg-full");
    let (hold, ready) = mpsc::channel();
    let (broker, agent, _) = start_agent(
        &store, "f1", "s-f1", 1, json!({}), empty_masker(), None,
        move |m, w| {
            if m["method"] == "session/prompt" {
                ready.recv_timeout(Duration::from_secs(5)).unwrap();
                ok_end_turn(w, &m["id"]);
            }
            true
        },
    );
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-f1");
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "s-f1", "prompt": [{"type": "text", "text": "busy-turn"}]}}));
    recv_until(&mut ctrl, |m| is_event(m, "turn_started"));
    for i in 1..MAX_QUEUE_LEN {
        let m = QueuedMsg::new(format!("m{i}"), Some("op".into()), None, true, true, None);
        assert_eq!(enqueue_msg(&store, "f1", m).unwrap().1, i);
    }
    let r64 = rpc_msg(&broker.socket_path, json!({"text": "m64", "from": "op"}));
    assert_eq!((&r64["result"]["status"], &r64["result"]["position"]), (&json!("queued"), &json!(MAX_QUEUE_LEN)));
    let overflow = rpc_msg(&broker.socket_path, json!({"text": "m65", "from": "op"}));
    assert_eq!(overflow["error"]["code"], ERR_MSG_QUEUE_FULL);
    assert!(overflow["error"]["message"].as_str().unwrap().contains("64 messages"));
    assert!(queue_path(&store, "f1").unwrap().exists());
    let pending_len = read_queued_msgs(&store, "f1")
        .unwrap()
        .iter()
        .filter(|m| m.state == crate::acp::queue::MsgState::Pending)
        .count();
    assert_eq!(pending_len, MAX_QUEUE_LEN);

    hold.send(()).unwrap();
    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn busy_v2_forwards_immediately_with_idempotency_key_and_masks_secrets() {
    let store = temp_store("msg-v2-mask");
    let masker = Arc::new(SecretMasker::from_pairs([("API_KEY", "sk-top-secret-999")]).unwrap());
    let prompts_seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let prompts_agent = Arc::clone(&prompts_seen);

    let (broker, agent, _) = start_agent(
        &store, "v2", "s-v2", 2, json!({}), Arc::clone(&masker), Some("/usr/bin/backmux".into()),
        move |m, w| {
            if m["method"] == "session/prompt" {
                let mut g = prompts_agent.lock().unwrap();
                g.push(m.clone());
                if g.len() == 2 {
                    ok_end_turn(w, &g[0]["id"]);
                    ok_end_turn(w, &g[1]["id"]);
                }
            }
            true
        },
    );
    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-v2");

    let r1 = rpc_msg(&broker.socket_path, json!({"text": "turn one", "from": "alice"}));
    let r2 = rpc_msg(&broker.socket_path, json!({"text": "key=sk-top-secret-999", "from": "bob"}));
    assert_eq!((&r1["result"]["status"], &r2["result"]["status"]), (&json!("sent"), &json!("sent")));
    let (id1, id2) = (r1["result"]["id"].as_str().unwrap(), r2["result"]["id"].as_str().unwrap());

    let (before, _) = recv_until(&mut obs, |m| is_event(m, "turn_ended"));
    let chunks: Vec<String> = before.iter().filter(|m| is_user_chunk(m)).map(|m| chunk_text(m).to_string()).collect();
    assert_eq!(chunks.len(), 2, "{chunks:?}");
    assert!(chunks[1].contains("key=[secret:API_KEY]") && !chunks[1].contains("sk-top-secret-999"));

    let got = prompts_seen.lock().unwrap();
    let k1 = got[0]["params"]["idempotencyKey"].as_str().expect("v2 idempotencyKey 1");
    let k2 = got[1]["params"]["idempotencyKey"].as_str().expect("v2 idempotencyKey 2");
    assert_eq!(k1.len(), 32, "128-bit hex key: {k1}");
    assert_eq!(k2.len(), 32, "128-bit hex key: {k2}");
    assert!(k1.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert!(k2.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert_ne!(k1, k2);
    assert_ne!(k1, id1);
    assert_ne!(k2, id2);

    let raw_log = fs::read_to_string(segment_path(&broker.event_log_path, 1)).unwrap();
    assert!(!raw_log.contains("sk-top-secret-999") && raw_log.contains("[secret:API_KEY]"));
    let _ = EventLog::read_from(segment_path(&broker.event_log_path, 1), 0).unwrap();
    assert!(!fs::read_to_string(msgs_history_path(&store, "v2").unwrap()).unwrap().contains("sk-top-secret-999"));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn busy_v1_with_steering_forwards_steering_and_shell_header_without_mcp() {
    let store = temp_store("msg-steer");
    let (prompt_tx, prompt_rx) = std::sync::mpsc::channel::<()>();
    let (steer_tx, steer_rx) = std::sync::mpsc::channel::<Value>();
    let (broker, agent, _) = start_agent(
        &store, "st1", "s-st1", 1, json!({"_meta": {"steering_supported": true}}),
        empty_masker(), Some("nonexistent_backmux_bin_xyz_999".into()),
        move |m, w| {
            if m["method"] == "session/prompt" {
                let _ = prompt_tx.send(());
            } else if m["method"] == "_session/steering" {
                let _ = steer_tx.send(m.clone());
                writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"accepted": true}})).unwrap();
            }
            true
        },
    );
    assert_eq!(rpc_msg(&broker.socket_path, json!({"text": "first", "from": "alice"}))["result"]["status"], "sent");
    prompt_rx.recv_timeout(Duration::from_secs(5)).expect("first prompt arrived on agent stdin");
    assert_eq!(rpc_msg(&broker.socket_path, json!({"text": "steer me", "from": "bob"}))["result"]["status"], "sent");

    let steer = steer_rx.recv_timeout(Duration::from_secs(5)).expect("steering arrived on agent stdin");
    let text = steer["params"]["prompt"][0]["text"].as_str().unwrap();
    let mid = steer["params"]["_meta"]["backmux"]["msg"]["id"].as_str().unwrap();
    assert!(text.contains(&format!("[msg from bob to st1; {mid} steered; reply: backmux msg bob \"...\"] steer me")), "{text}");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

// With no controller, the broker answers this request after processing all
// preceding replies from the same agent pipe.
fn confirm_after_replies(w: &mut PipeWriter, sid: &str) {
    let reject = json!([{"optionId":"no", "name":"Reject", "kind":"reject_once"}]);
    writeln!(w, "{}", perm_request(901, sid, Some("read"), reject)).unwrap();
}

#[test]
fn headless_msg_with_zero_clients_replays_to_later_attach() {
    let store = temp_store("msg-headless");
    let (done, confirmed) = mpsc::channel();
    let (broker, agent, _) = start_agent(
        &store, "hl1", "s-hl1", 2, json!({}), empty_masker(), Some("/usr/bin/backmux".into()),
        move |m, w| {
            if m["method"] == "session/prompt" {
                writeln!(w, "{}", update("s-hl1", "headless answer")).unwrap();
                ok_end_turn(w, &m["id"]);
                confirm_after_replies(w, "s-hl1");
            } else if m["id"] == 901 {
                done.send(()).unwrap();
            }
            true
        },
    );
    assert_eq!(rpc_msg(&broker.socket_path, json!({"text": "run headless", "from": "op"}))["result"]["status"], "sent");
    confirmed.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut late = TestClient::connect(&broker.socket_path);
    late.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 2}}));
    assert_eq!(late.recv_until_id(1).1["result"]["_meta"]["backmux"]["role"], "controller");
    let (replayed, _) = join(&mut late, 2, "s-hl1");
    let u = replayed.iter().position(is_user_chunk).expect("replayed prompt");
    let a = replayed.iter().position(|m| m["params"]["update"]["text"] == "headless answer").expect("replayed answer");
    assert!(u < a && chunk_text(&replayed[u]).ends_with(" run headless"));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn agy_v1_accepts_an_update_and_keeps_the_controller_until_the_final_answer() {
    let store = temp_store("msg-agy-v1");
    let mut first = None;
    let init = json!({
        "protocolVersion":1,
        "agentInfo":{"name":"Antigravity ACP Server","version":"1.6.1"},
        "agentCapabilities":{"_meta":{"antigravity":{"turnUsage":true}}}
    });
    let (broker, agent, _) = start_agent_with_init(
        &store, "agy1", "s-agy", init, empty_masker(), None,
        move |m, w| {
            assert_eq!(m["method"], "session/prompt");
            assert!(m["params"].get("idempotencyKey").is_none());
            if let Some(original) = first.take() {
                assert_eq!(m["params"]["_meta"]["backmux"]["msg"]["route"], "direct");
                ok_end_turn(w, &original);
                writeln!(w, "{}", update("s-agy", "completed with update")).unwrap();
                ok_end_turn(w, &m["id"]);
            } else {
                first = Some(m["id"].clone());
            }
            true
        },
    );
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-agy");
    ctrl.send(&json!({"jsonrpc":"2.0","id":72,"method":"session/prompt",
        "params":{"sessionId":"s-agy","prompt":[{"type":"text","text":"work"}]}}));
    recv_until(&mut ctrl, |m| is_event(m, "turn_started"));
    let r = rpc_msg(&broker.socket_path, json!({"text":"update","from":"bob"}));
    assert_eq!(r["result"]["status"], "sent");
    let (before, response) = ctrl.recv_until_id(72);
    assert_eq!(response["result"]["stopReason"], "end_turn");
    assert!(before.iter().any(|m| m["params"]["update"]["text"] == "completed with update"));
    assert_eq!(before.iter().filter(|m| is_event(m, "turn_ended")).count(), 1);
    assert!(read_queued_msgs(&store, "agy1").unwrap().is_empty());
    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
    let _ = fs::remove_dir_all(store);
}
