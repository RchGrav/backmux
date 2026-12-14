//! Both ends of the broker allocate request IDs. Cancellation follows the
//! original requester and the currently assigned controller.
use super::{
    server_fix_tests::{join, start_with_init},
    server_tests::{PipeWriter, TestClient},
};
use crate::api::Application;
use serde_json::{json, Value};
use std::io::Write;

const BROKER: &str = "012345abcdef";
fn standard() -> Value {
    json!({"protocolVersion":2,"info":{"name":"test","version":"1"},"capabilities":{"session":{}}})
}
fn send(w: &mut PipeWriter, msg: Value) {
    writeln!(w, "{msg}").unwrap();
}
fn state(w: &mut PipeWriter, name: &str, reason: &str) {
    send(
        w,
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s",
        "update":{"sessionUpdate":"state_update","state":name,"stopReason":reason}}}),
    );
}

#[test]
fn withdrawing_one_permission_after_control_transfer_keeps_the_other_pending() {
    let store = tempfile::tempdir().unwrap();
    let (broker,agent,seen)=start_with_init(store.path(), BROKER,"s",standard(), |m,w| {
        match m["method"].as_str() {
            Some("session/prompt") => {
                send(w,json!({"jsonrpc":"2.0","id":m["id"],"result":{"messageId":"one"}}));
                state(w,"running","");
                for id in ["foreground","background"] {
                    send(w,json!({"jsonrpc":"2.0","method":"session/request_permission","id":id,
                        "params":{"sessionId":"s","toolCall":{"toolCallId":id,"title":id},"options":[]}}));
                }
            }
            Some("session/cancel") => {
                for id in ["unknown","foreground","foreground"] {
                    send(w,json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":id}}));
                }
                state(w,"idle","cancelled");
            }
            Some("session/list") => send(w,json!({"jsonrpc":"2.0","id":m["id"],"result":{"sessions":[]}})),
            _=>{}
        }
    }).unwrap();
    let mut first = TestClient::connect(&broker.socket_path);
    join(&mut first, 1, "s");
    first.send(&json!({"jsonrpc":"2.0","method":"session/prompt","id":2,"params":{"sessionId":"s","prompt":[]}}));
    let boxes = |c: &mut TestClient| {
        let mut ids = vec![];
        while ids.len() < 2 {
            let m = c.recv();
            if m["method"] == "session/request_permission" {
                ids.push(m["id"].clone());
            }
        }
        ids
    };
    let old = boxes(&mut first);
    let mut second = TestClient::connect(&broker.socket_path);
    join(&mut second, 1, "s");
    second.send(&json!({"jsonrpc":"2.0","method":"_backmux/take_control","id":2}));
    let new = boxes(&mut second);
    assert_ne!(old, new);
    second.send(&json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":"s"}}));
    let mut withdrawn = vec![];
    loop {
        let msg = second.recv();
        if msg["method"] == "$/cancel_request" {
            withdrawn.push(msg["params"]["requestId"].clone());
        }
        if msg["params"]["update"]["stopReason"] == "cancelled" {
            break;
        }
    }
    assert_eq!(withdrawn, [new[0].clone()]);
    // A late reply cannot turn the withdrawn request into an approval.
    for id in new {
        second.send(&json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"selected","optionId":"allow"}}}));
    }
    second.send(&json!({"jsonrpc":"2.0","method":"session/list","id":9}));
    second.recv_until_id(9);
    let replies = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["result"].is_object())
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0]["id"], "foreground");
    assert_eq!(replies[0]["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(replies[1]["id"], "background");
    assert_eq!(replies[1]["result"]["outcome"]["optionId"], "allow");
    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
}

#[test]
fn only_the_originating_client_can_withdraw_its_pending_request() {
    let store = tempfile::tempdir().unwrap();
    let (broker,agent,seen)=start_with_init(store.path(),BROKER,"s",standard(),|m,w|{
        match m["method"].as_str() {
            Some("session/prompt")=>state(w,"running",""),
            Some("$/cancel_request")=>{
                send(w,json!({"jsonrpc":"2.0","id":m["params"]["requestId"],"error":{"code":-32800,"message":"Dropped"}}));
                state(w,"idle","cancelled");
            }
            Some("session/list")=>send(w,json!({"jsonrpc":"2.0","id":m["id"],"result":{"sessions":[]}})),
            _=>{}
        }
    }).unwrap();
    let mut ctrl = TestClient::connect(&broker.socket_path);
    join(&mut ctrl, 1, "s");
    ctrl.send(&json!({"jsonrpc":"2.0","method":"session/prompt","id":"local","params":{"sessionId":"s","prompt":[]}}));
    while ctrl.recv()["params"]["update"]["state"] != "running" {}
    let mut other = TestClient::connect(&broker.socket_path);
    join(&mut other, 1, "s");
    let cancel =
        json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":"local"}});
    other.send(&cancel);
    other.send(&json!({"jsonrpc":"2.0","method":"_backmux/take_control","id":2}));
    other.recv_until_id(2);
    ctrl.send(&cancel);
    loop {
        let m = ctrl.recv();
        if m["id"] == "local" {
            assert_eq!(m["error"]["code"], -32800);
            break;
        }
    }
    ctrl.send(&cancel);
    ctrl.send(&json!({"jsonrpc":"2.0","method":"initialize","id":3}));
    ctrl.recv_until_id(3);
    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
    let seen = seen.lock().unwrap();
    let request = seen
        .iter()
        .find(|m| m["method"] == "session/prompt")
        .unwrap();
    let cancellations = seen
        .iter()
        .filter(|m| m["method"] == "$/cancel_request")
        .collect::<Vec<_>>();
    assert_eq!(cancellations.len(), 1);
    assert!(request["id"].is_number());
    assert_eq!(request["id"], cancellations[0]["params"]["requestId"]);
}

fn action(app: &mut Application, method: &str, args: Value) -> Value {
    app.dispatch(method, args, None).unwrap().body
}
fn through(app: &mut Application, id: &Value, cursor: &mut Value, until: &str) -> Value {
    loop {
        let page = action(
            app,
            "operation.read",
            json!({"id":id,"cursor":cursor,"wait_ms":3000}),
        );
        assert_ne!(page["cursor"], *cursor, "{page}");
        *cursor = page["cursor"].clone();
        let data = &page["data"];
        if data["state"] != "running"
            || data["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["params"]["update"]["state"] == until)
        {
            return data.clone();
        }
    }
}

#[test]
fn action_client_keeps_the_turn_open_after_insertion_and_cancels_by_operation() {
    let store = tempfile::tempdir().unwrap();
    let mut count = 0;
    let (broker,agent,_) = start_with_init(store.path(),BROKER,"s",standard(),move|m,w|{
        match m["method"].as_str() {
            Some("session/prompt")=>{
                count+=1;
                let ack=json!({"jsonrpc":"2.0","id":m["id"],"result":{"messageId":format!("user-{count}")}});
                if count==1 {send(w,ack);state(w,"running","");}
                else if count==2 {send(w,ack);}
                else {
                    state(w,"running","");
                    for (sid,kind,t) in [("s","agent_message","initial"),("other","agent_message_chunk","ignored"),
                        ("s","agent_message","replacement"),("s","agent_message_chunk"," text")] {
                        send(w,json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,
                            "update":{"sessionUpdate":kind,"messageId":"a","content":{"type":"text","text":t}}}}));
                    }
                    state(w,"idle","end_turn");
                    send(w,ack);
                }
            }
            Some("session/cancel")=>state(w,"idle","cancelled"),
            _=>{}
        }
    }).unwrap();
    let mut app = Application::new(store.path().into());
    let attach = action(&mut app, "bmux.sessions.attach", json!({"broker":BROKER}));
    assert_eq!(attach["data"]["session"], "s", "{attach}");
    let prompt = action(
        &mut app,
        "agent.prompt",
        json!({"broker":BROKER,"text":"start"}),
    );
    let id = &prompt["data"]["id"];
    let mut cursor = json!("1");
    let data = through(&mut app, id, &mut cursor, "running");
    assert_eq!(data["state"], "running");
    let steer = action(
        &mut app,
        "agent.steer",
        json!({"broker":BROKER,"text":"adjust"}),
    );
    let inserted = through(&mut app, &steer["data"]["id"], &mut json!("1"), "");
    assert_eq!(inserted["result"]["data"]["result"]["messageId"], "user-2");
    action(&mut app, "operation.cancel", json!({"id":id}));
    let data = through(&mut app, id, &mut cursor, "");
    assert_eq!(data["state"], "cancelled");
    assert_eq!(data["result"]["data"]["messageId"], "user-1");
    let reply = app
        .call(
            "bmux.sessions.prompt",
            json!({"broker":BROKER,"text":"answer"}),
        )
        .unwrap();
    assert_eq!(reply["data"]["messageId"], "user-3");
    assert_eq!(reply["data"]["text"], "replacement text");
    assert_eq!(reply["data"]["result"]["stopReason"], "end_turn");
    drop(app);
    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
}

#[test]
fn target_cancellation_is_scoped_by_reporting_session_and_expires_on_exit() {
    let store = tempfile::tempdir().unwrap();
    let (broker,agent,seen) = start_with_init(store.path(),BROKER,"s",standard(),|m,w| {
        let send_update = |w:&mut PipeWriter, sid:&str, update:Value| {
            send(w,json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":sid,"update":update}}));
        };
        match m["method"].as_str() {
            Some("session/list")=>{
                if m["params"]["cursor"].is_string() {
                    assert_eq!(m["params"]["cursor"],"next");
                    send(w,json!({"jsonrpc":"2.0","id":m["id"],"result":{"sessions":[]}}));
                } else {
                    send_update(w,"s",json!({"sessionUpdate":"subagent_update","sessionId":"worker","title":"Tests"}));
                    send_update(w,"worker",json!({"sessionUpdate":"terminal_update","terminalId":"t","capabilities":{"cancel":{}}}));
                    send(w,json!({"jsonrpc":"2.0","id":m["id"],"result":{"nextCursor":"next",
                        "sessions":[{"sessionId":"another","cwd":"/tmp"}]}}));
                }
            }
            Some("terminal/cancel")=>{
                send_update(w,"worker",json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":9}}));
                send(w,json!({"jsonrpc":"2.0","id":m["id"],"result":{}}));
            }
            _=>{}
        }
    }).unwrap();
    let mut app = Application::new(store.path().into());
    let page = action(&mut app, "bmux.sessions.discover", json!({"broker":BROKER}));
    assert_eq!(
        page["data"]["sessions"][0]["sessionId"], "another",
        "{page}"
    );
    let next = action(
        &mut app,
        "agent.discover",
        page["next"]["arguments"].clone(),
    );
    assert_eq!(next["data"]["sessions"], json!([]));
    let cancel = |app: &mut Application, sid: &str| {
        action(
            app,
            "agent.cancel",
            json!({
                "broker":BROKER,"activity":{"sessionId":sid,"id":"t","kind":"terminal"}
            }),
        )
    };
    assert_eq!(cancel(&mut app, "s")["error"]["code"], "not_cancellable");
    // Another client can take control while the previous client has a
    // selection open. The new client's no-history join includes capabilities.
    let mut other = Application::new(store.path().into());
    action(&mut other, "agent.attach", json!({"broker":BROKER}));
    assert_eq!(cancel(&mut other, "worker")["status"], "accepted");
    assert_eq!(
        cancel(&mut other, "worker")["error"]["code"],
        "not_cancellable"
    );
    let mut raw = TestClient::connect(&broker.socket_path);
    join(&mut raw, 1, "s");
    raw.send(&json!({"jsonrpc":"2.0","id":3,"method":"_backmux/take_control","params":{}}));
    raw.recv_until_id(3);
    raw.send(&json!({"jsonrpc":"2.0","id":4,"method":"terminal/cancel",
        "params":{"sessionId":"worker","terminalId":"t"}}));
    let (_, reply) = raw.recv_until_id(4);
    assert_eq!(reply["error"]["code"], -32602);
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|m| m["method"] == "terminal/cancel")
            .count(),
        1
    );
    broker.shutdown_and_join().unwrap();
    agent.join().unwrap();
}
