//! Broker tests for prompts shown to other clients, turn state events, and
//! client names.

use std::fs;
use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::acp::server_fix_tests::{is_event, join, start_fake, update};
use crate::acp::server_tests::{temp_store, TestClient};

fn is_user_chunk(m: &Value) -> bool {
    m["method"] == "session/update" && m["params"]["update"]["sessionUpdate"] == "user_message_chunk"
}

fn chunk_text(m: &Value) -> &str {
    m["params"]["update"]["content"]["text"].as_str().unwrap_or("")
}

fn send_prompt(c: &mut TestClient, id: i64, sid: &str, blocks: Value) {
    c.send(&json!({"jsonrpc": "2.0", "id": id, "method": "session/prompt", "params": {"sessionId": sid, "prompt": blocks}}));
}

/// Reads until a message matches `pred`, returning the messages before it and it.
fn recv_until(c: &mut TestClient, pred: impl Fn(&Value) -> bool) -> (Vec<Value>, Value) {
    let mut before = Vec::new();
    loop {
        let m = c.recv();
        if pred(&m) {
            return (before, m);
        }
        before.push(m);
    }
}

/// A fake agent that answers each prompt with one update and the response.
fn replying_agent(sid: &'static str) -> impl FnMut(&Value, &mut crate::acp::server_tests::PipeWriter) + Send {
    move |m, w| {
        if m["method"] == "session/prompt" {
            writeln!(w, "{}", update(sid, "the reply")).unwrap();
            writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": m["id"], "result": {"stopReason": "end_turn"}})).unwrap();
        }
    }
}

#[test]
fn prompt_is_shown_to_others_and_replayed_but_not_echoed() {
    let store = temp_store("promptreplay");
    let (broker, agent, _) = start_fake(&store, "pr1", "s-pr", replying_agent("s-pr")).unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-pr");
    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-pr");

    let blocks = json!([
        {"type": "text", "text": "fix the tests"},
        {"type": "image", "data": "AAAA", "mimeType": "image/png"},
        {"type": "resource_link", "uri": "file:///a.txt", "name": "a.txt"}
    ]);
    send_prompt(&mut ctrl, 2, "s-pr", blocks);
    let (to_ctrl, _) = ctrl.recv_until_id(2);
    assert!(!to_ctrl.iter().any(is_user_chunk), "the sender gets no echo: {to_ctrl:?}");

    // The observer sees the prompt, then the reply.
    let (before, reply) = recv_until(&mut obs, |m| m["params"]["update"]["text"] == "the reply");
    let texts: Vec<&str> = before.iter().filter(|m| is_user_chunk(m)).map(chunk_text).collect();
    assert_eq!(texts, ["fix the tests", "[image]", "[resource: file:///a.txt]"]);
    assert!(before.iter().filter(|m| is_user_chunk(m)).all(|m| m["params"]["_meta"]["backmux"]["replayed"] == false));
    assert!(reply["params"]["_meta"]["backmux"]["replayed"].is_null());

    // A client that joins later gets the prompt in the replay, before the reply.
    let mut late = TestClient::connect(&broker.socket_path);
    let (replayed, _) = join(&mut late, 1, "s-pr");
    let user = replayed.iter().position(is_user_chunk).expect("prompt in replay");
    let agent_reply = replayed.iter().position(|m| m["params"]["update"]["text"] == "the reply").unwrap();
    assert!(user < agent_reply, "{replayed:?}");
    assert_eq!(chunk_text(&replayed[user]), "fix the tests");
    assert_eq!(replayed[user]["params"]["_meta"]["backmux"]["replayed"], true);
    assert!(!replayed.iter().any(|m| is_event(m, "turn_started") || is_event(m, "turn_ended")));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn turn_events_reach_controller_and_observer_and_a_mid_turn_joiner() {
    let store = temp_store("turns");
    // The prompt is answered only when the controller cancels it.
    let held: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let held_agent = Arc::clone(&held);
    let (broker, agent, _) = start_fake(&store, "tu1", "s-tu", move |m, w| match m["method"].as_str() {
        Some("session/prompt") => *held_agent.lock().unwrap() = Some(m["id"].clone()),
        Some("session/cancel") => {
            let id = held_agent.lock().unwrap().take().unwrap();
            writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": id, "result": {"stopReason": "cancelled"}})).unwrap();
        }
        _ => {}
    })
    .unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s-tu");
    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-tu");

    send_prompt(&mut ctrl, 2, "s-tu", json!([{"type": "text", "text": "slow"}]));
    recv_until(&mut ctrl, |m| is_event(m, "turn_started"));
    let (before, _) = recv_until(&mut obs, |m| is_event(m, "turn_started"));
    assert!(before.iter().any(is_user_chunk), "prompt before turn_started: {before:?}");

    // A joiner during the turn gets turn_started at the end of the replay.
    let mut late = TestClient::connect(&broker.socket_path);
    let (replayed, _) = join(&mut late, 1, "s-tu");
    let at = replayed.iter().position(|m| is_event(m, "turn_started")).expect("turn_started");
    let is_marker = |m: &Value| m["params"]["_meta"]["backmux"]["replay_complete"] == true;
    assert!(at > 0 && replayed[..at].iter().all(|m| !is_marker(m)), "{replayed:?}");
    assert!(is_marker(&replayed[at + 1]));
    assert_eq!(replayed[at + 2]["params"]["update"]["sessionUpdate"], "state_update");
    assert!(is_marker(&replayed[at + 3]));
    assert_eq!(replayed.iter().filter(|m| is_event(m, "turn_started")).count(), 1);

    ctrl.send(&json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s-tu"}}));
    let (before, resp) = ctrl.recv_until_id(2);
    assert_eq!(resp["result"]["stopReason"], "cancelled");
    let ended = before.iter().find(|m| is_event(m, "turn_ended")).expect("turn_ended to the controller");
    assert_eq!(ended["params"]["event"]["stopReason"], "cancelled");
    for c in [&mut obs, &mut late] {
        let (_, ended) = recv_until(c, |m| is_event(m, "turn_ended"));
        assert_eq!(ended["params"]["event"]["stopReason"], "cancelled");
    }

    // After the turn, a joiner gets no turn_started.
    let mut after = TestClient::connect(&broker.socket_path);
    let (replayed, _) = join(&mut after, 1, "s-tu");
    assert!(!replayed.iter().any(|m| is_event(m, "turn_started")), "{replayed:?}");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn controller_changed_names_both_clients() {
    let store = temp_store("names");
    let (broker, agent, _) = start_fake(&store, "nm1", "s-nm", replying_agent("s-nm")).unwrap();
    let mut alice = TestClient::connect(&broker.socket_path);
    alice.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": 2, "_meta": {"backmux": {"client": {"name": "alice's\u{7} interface"}}}}}));
    alice.recv_until_id(1);
    join(&mut alice, 2, "s-nm");
    let mut editor = TestClient::connect(&broker.socket_path);
    editor.send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 2}}));
    let (_, init) = editor.recv_until_id(1);
    let editor_id = init["result"]["_meta"]["backmux"]["clientId"].as_u64().unwrap();
    join(&mut editor, 2, "s-nm");

    editor.send(&json!({"jsonrpc": "2.0", "id": 3, "method": "_backmux/take_control"}));
    let (_, changed) = recv_until(&mut alice, |m| is_event(m, "controller_changed"));
    let ev = &changed["params"]["event"];
    assert_eq!(ev["controllerName"], format!("editor {editor_id}"));
    assert_eq!(ev["previousName"], "alice's interface");

    // A controller that leaves is named too.
    drop(editor);
    let (_, left) = recv_until(&mut alice, |m| is_event(m, "controller_changed"));
    assert!(left["params"]["event"]["controllerName"].is_null());
    assert_eq!(left["params"]["event"]["previousName"], format!("editor {editor_id}"));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn insertion_keeps_control_and_replay_busy_until_a_single_idle_transition() {
    let store = temp_store("v2-insertion");
    let (broker, agent, _) = start_fake(&store, "insert", "s-two", move |m, w| {
        let state = |sid: &str, name: &str| json!({
            "jsonrpc":"2.0","method":"session/update",
            "params":{"sessionId":sid,"update":{"sessionUpdate":"state_update","state":name}}
        });
        match m["method"].as_str() {
            Some("session/prompt") => {
                writeln!(w, "{}", json!({"jsonrpc":"2.0","id":m["id"],"result":{"messageId":"u1"}})).unwrap();
                writeln!(w, "{}", state("s-two", "running")).unwrap();
                writeln!(w, "{}", state("child", "idle")).unwrap();
                writeln!(w, "{}", state("s-two", "requires_action")).unwrap();
            }
            Some("session/cancel") => {
                let mut idle = state("s-two", "idle");
                idle["params"]["update"]["stopReason"] = json!("cancelled");
                writeln!(w, "{idle}\n{idle}").unwrap();
                writeln!(w, "{}", update("s-two", "after-cancel")).unwrap();
            }
            _ => {}
        }
    }).unwrap();
    let mut c = TestClient::connect(&broker.socket_path);
    join(&mut c, 1, "s-two");
    send_prompt(&mut c, 2, "s-two", json!([{"type":"text","text":"hello"}]));
    let (before, ack) = c.recv_until_id(2);
    assert_eq!(ack["result"]["messageId"], "u1");
    assert!(before.iter().any(|m| is_event(m, "turn_started")));
    assert!(!before.iter().any(|m| is_event(m, "turn_ended")));
    recv_until(&mut c, |m| m["params"]["update"]["state"] == "requires_action");

    let mut late = TestClient::connect(&broker.socket_path);
    late.send(&json!({"jsonrpc":"2.0","id":3,"method":"initialize","params":{
        "protocolVersion":2,"info":{"name":"tester","version":"1"},"capabilities":{}
    }}));
    assert_eq!(late.recv_until_id(3).1["result"]["_meta"]["backmux"]["activeTurns"], 1);
    let (snapshot, _) = join(&mut late, 4, "s-two");
    let updates: Vec<_> = snapshot.iter().filter(|m| m["method"] == "session/update").collect();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["params"]["update"]["state"], "requires_action");
    c.send(&json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s-two"}}));
    for client in [&mut c, &mut late] {
        let (frames, _) = recv_until(client, |m| m["params"]["update"]["text"] == "after-cancel");
        let ends: Vec<_> = frames.iter().filter(|m| is_event(m, "turn_ended")).collect();
        assert_eq!(ends.len(), 1);
        assert_eq!(ends[0]["params"]["event"]["stopReason"], "cancelled");
    }
    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
    let _ = fs::remove_dir_all(store);
}
