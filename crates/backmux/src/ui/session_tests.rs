//! Tests of the session state machine against recorded broker lines.

use serde_json::{json, Value};

use super::commands::TranscriptEntry;
use super::session::{Effect, Session, SessionTarget};
use super::status::SessionState;

fn target(want_control: bool) -> SessionTarget {
    SessionTarget {
        broker_id: "b1".into(),
        harness: "fake".into(),
        machine: None,
        cwd: "/work".into(),
        want_control,
        client_name: "rich's interface".into(),
        desired_policy: None,
    }
}

fn sends(effects: &[Effect]) -> Vec<Value> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send(v) => Some(v.clone()),
            Effect::Print(_) => None,
        })
        .collect()
}

fn printed(effects: &[Effect]) -> Vec<TranscriptEntry> {
    effects
        .iter()
        .flat_map(|e| match e {
            Effect::Print(p) => p.clone(),
            Effect::Send(_) => Vec::new(),
        })
        .collect()
}

fn feed(s: &mut Session, msg: Value) -> Vec<Effect> {
    s.handle_line(&msg.to_string())
}

fn options() -> Value {
    json!([
        {"id": "model", "name": "Model", "category": "model", "currentValue": "opus",
         "options": [{"value": "opus", "name": "opus"}, {"value": "sonnet", "name": "sonnet"}]},
        {"id": "effort", "name": "Thinking", "category": "thought_level", "currentValue": "high",
         "options": [{"value": "high", "name": "high"}]},
        {"id": "mode", "name": "Mode", "category": "mode", "currentValue": "default",
         "options": [{"value": "default", "name": "Default"}, {"value": "plan", "name": "Plan"}]}
    ])
}

fn update(kind: &str, text: &str) -> Value {
    update_for("s1", kind, text)
}

fn update_for(session_id: &str, kind: &str, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session_id,
        "update": {"sessionUpdate": kind, "content": {"type": "text", "text": text}}}})
}

/// Joins a v1 broker directly as controller (client 3) with no retry round trip.
fn joined_v1() -> Session {
    let mut s = Session::new(target(true));
    let init = sends(&s.start());
    assert_eq!(init[0]["method"], "initialize");
    assert_eq!(init[0]["params"]["protocolVersion"], 2);
    assert_eq!(init[0]["params"]["_meta"]["backmux"]["role"], "controller");
    let init_done = feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 1,
        "_meta": {"backmux": {"role": "controller", "sessionId": "s1", "clientId": 3}}}}));
    assert!(printed(&init_done).is_empty());
    let join = sends(&init_done);
    assert_eq!(join[0]["method"], "session/load");
    assert_eq!(join[0]["params"]["sessionId"], "s1");
    assert_eq!(join[0]["params"]["cwd"], "/work");
    assert_eq!(s.state(), SessionState::Connecting);

    let replay = printed(&feed(&mut s, update("agent_message_chunk", "earlier reply")));
    assert!(replay.is_empty());
    feed(&mut s, json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
        "update": {"sessionUpdate": "available_commands_update",
                   "availableCommands": [{"name": "review", "description": "Review changes", "input": {"hint": "path"}}]}}}));
    let done = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s1", "event": {"type": "replay_complete", "last_seq": 9}}})));
    assert!(matches!(&done[0], TranscriptEntry::Styled(l) if l.to_string() == "earlier reply"));
    let joined = feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {"sessionId": "s1",
        "configOptions": options(), "_meta": {"backmux": {"role": "controller"}}}}));
    assert_eq!(printed(&joined)[0], TranscriptEntry::Dim("fake · ACP connected · direct (harness login) · opus · sign-in unverified".into()));
    s
}

#[test]
fn only_current_auth_failures_request_signin() {
    let mut s = joined_v1();
    let error = json!({"message":"Request rejected","data":{"errorKind":"authentication_failed"}});
    feed(&mut s, json!({"method":"_backmux/event","params":{"replayed":true,
        "event":{"type":"turn_ended","stopReason":"error","error":error}}}));
    assert!(!s.needs_signin);
    s.prompt("first");
    feed(&mut s, json!({"id":3,"error":{"code":-32000,"message":"turn already active"}}));
    assert!(!s.needs_signin);
    s.prompt("second");
    feed(&mut s, json!({"id":4,"result":{"stopReason":"error","error":error}}));
    assert!(s.needs_signin);
}

#[test]
fn joins_replays_and_reports_status_and_commands() {
    let mut s = joined_v1();
    assert_eq!(s.state(), SessionState::Idle { controlling: true });
    assert_eq!(s.agent_status().format_right(), "fake · direct · opus · thinking: high · mode: Default");
    let cmds = s.take_commands().expect("commands");
    assert_eq!(cmds[0].slash_name(), "/review");
    assert_eq!(cmds[0].usage, "path");
    assert!(s.take_commands().is_none());
    feed(&mut s, json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1",
        "update": {"sessionUpdate": "config_option_update", "configOptions": [
            {"id": "model", "category": "model", "currentValue": "sonnet",
             "options": [{"value": "sonnet", "name": "sonnet"}]}]}}}));
    assert_eq!(s.agent_status().format_right(), "fake · direct · sonnet");
}

#[test]
fn a_v1_turn_streams_text_folds_reasoning_and_queues_the_next_prompt() {
    let mut s = joined_v1();
    let eff = s.prompt("hi");
    let sent = sends(&eff);
    assert_eq!(sent[0]["method"], "session/prompt");
    assert_eq!(sent[0]["params"]["prompt"], json!([{"type": "text", "text": "hi"}]));
    assert_eq!(printed(&eff)[0], TranscriptEntry::UserMessage("hi".into()));
    assert_eq!(s.state(), SessionState::Running { controlling: true });

    let queued = s.prompt("next");
    assert!(sends(&queued).is_empty());
    assert!(printed(&queued).is_empty(), "queued prompt stays dim in live area until sent");
    assert_eq!(s.queued().front().map(String::as_str), Some("next"));

    assert!(printed(&feed(&mut s, update("agent_thought_chunk", "Checking the files"))).is_empty());
    let text = printed(&feed(&mut s, update("agent_message_chunk", "Hello ")));
    assert_eq!(text, vec![TranscriptEntry::Dim("Reasoning · Checking the files".into())]);
    assert!(printed(&feed(&mut s, update("user_message_chunk", "hi"))).is_empty());
    feed(&mut s, update("agent_message_chunk", "world."));
    assert_eq!(s.last_thought(), "Checking the files");

    let cancel_eff = s.cancel();
    let cancel = sends(&cancel_eff);
    assert_eq!(cancel[0]["method"], "session/cancel");
    assert!(cancel[0].get("id").is_none());
    assert!(printed(&cancel_eff).is_empty());
    assert_eq!(s.state(), SessionState::Stopping { controlling: true });

    let end = feed(&mut s, json!({"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "end_turn"}}));
    let completed = printed(&end);
    assert!(completed.iter().any(|e| matches!(e, TranscriptEntry::Styled(l) if l.to_string() == "Hello world.")));
    assert!(completed.contains(&TranscriptEntry::Notice("The agent finished after the interrupt request.".into())));
    assert!(!completed.contains(&TranscriptEntry::Notice("Interrupted.".into())));
    let next = sends(&end);
    assert_eq!(next[0]["params"]["prompt"][0]["text"], "next");
    assert_eq!(s.state(), SessionState::Running { controlling: true });
    let end2 = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "cancelled"}})));
    assert!(end2.contains(&TranscriptEntry::Notice("Interrupted.".into())));
    assert_eq!(s.state(), SessionState::Idle { controlling: true });
}

#[test]
fn control_moves_and_ctrl_t_takes_it_back() {
    let mut s = joined_v1();
    let moved = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {
        "sessionId": "s1", "replayed": false, "event": {"type": "controller_changed", "controller": 4, "previous": 3}}})));
    assert!(matches!(&moved[0], TranscriptEntry::Notice(t) if t.starts_with("Control moved to client 4")));
    assert_eq!(s.state(), SessionState::Idle { controlling: false });
    let refused = s.prompt("hello");
    assert!(sends(&refused).is_empty());
    assert!(printed(&refused).iter().any(|e| matches!(e, TranscriptEntry::Notice(t) if t.contains("Ctrl-T"))));

    let take = sends(&s.take_control());
    assert_eq!(take[0]["method"], "_backmux/take_control");
    let id = take[0]["id"].clone();
    feed(&mut s, json!({"jsonrpc": "2.0", "id": id, "result": {"role": "controller"}}));
    assert!(s.controlling());

    let denied = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "id": 99, "error": {"code": -31001, "message": "read-only observer"}})));
    assert!(denied.is_empty(), "an unknown ID is ignored");
}

#[test]
fn shift_tab_sets_the_next_mode() {
    let mut s = joined_v1();
    let set = sends(&s.cycle_mode());
    assert_eq!(set[0]["method"], "session/set_config_option");
    assert_eq!(set[0]["params"], json!({"sessionId": "s1", "configId": "mode", "value": "plan"}));
    let mut opts = options();
    opts[2]["currentValue"] = json!("plan");
    let shown = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "id": set[0]["id"], "result": {"configOptions": opts}})));
    assert_eq!(shown[0], TranscriptEntry::Notice("Mode: Plan".into()));
}

#[test]
fn a_v2_observer_joins_with_resume_and_prompts_during_a_turn() {
    let mut s = Session::new(target(false));
    let init = sends(&s.start());
    assert!(init[0]["params"]["_meta"]["backmux"]["role"].is_null());
    assert_eq!(init[0]["params"]["_meta"]["backmux"]["client"]["name"], "rich's interface");
    let init_done = feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 2,
        "_meta": {"backmux": {"role": "observer", "sessionId": "s2", "clientId": 5}}}}));
    assert_eq!(sends(&init_done)[0]["method"], "session/resume");
    assert!(matches!(&printed(&init_done)[0], TranscriptEntry::Notice(t) if t.contains("read-only")));
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {"sessionId": "s2",
        "_meta": {"backmux": {"role": "observer"}}}}));
    assert_eq!(s.state(), SessionState::Idle { controlling: false });
    let user = printed(&feed(&mut s, update_for("s2", "user_message_chunk", "from the editor")));
    assert!(user.is_empty());
    let shown = printed(&feed(&mut s, update_for("s2", "agent_message_chunk", "ok\n")));
    assert_eq!(shown[0], TranscriptEntry::UserMessage("from the editor".into()));

    // Another client's turn shows as running; a named controller is named.
    let event = |ev: Value| json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {"sessionId": "s2", "event": ev}});
    feed(&mut s, event(json!({"type": "turn_started"})));
    assert_eq!(s.state(), SessionState::Running { controlling: false });
    feed(&mut s, event(json!({"type": "turn_ended", "stopReason": "end_turn"})));
    assert_eq!(s.state(), SessionState::Idle { controlling: false });
    let moved = printed(&feed(&mut s, event(json!({"type": "controller_changed", "controller": 6, "controllerName": "alice's interface"}))));
    assert!(moved.contains(&TranscriptEntry::Notice("Control moved to alice's interface.".into())), "{moved:?}");

    feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {"sessionId": "s2",
        "event": {"type": "controller_changed", "controller": 5, "previous": null}}}));
    assert!(s.controlling());
    assert_eq!(sends(&s.prompt("one")).len(), 1);
    assert_eq!(sends(&s.prompt("two")).len(), 1, "v2 takes a prompt during a turn");
}

#[test]
fn permission_requests_open_the_box_and_other_requests_are_refused() {
    let mut s = joined_v1();
    let eff = feed(&mut s, json!({"jsonrpc": "2.0", "id": 7, "method": "session/request_permission",
        "params": {"sessionId": "s1", "toolCall": {"title": "Run tests"}, "options": []}}));
    assert!(sends(&eff).is_empty());
    assert!(s.state() == SessionState::WaitingForUser { controlling: true, count: 1 });
    let eff = feed(&mut s, json!({"jsonrpc": "2.0", "id": 8, "method": "fs/read_text_file", "params": {}}));
    assert_eq!(sends(&eff)[0]["error"]["code"], -32601);
}

fn tool_update(kind: &str, fields: Value) -> Value {
    let mut update = fields;
    update["sessionUpdate"] = json!(kind);
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": update}})
}

fn ask_permission(id: u64) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {"sessionId": "s1",
        "toolCall": {"toolCallId": "t2", "title": "Remove the build folder", "kind": "execute",
                     "rawInput": {"command": "rm -rf build"}},
        "options": [{"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]}})
}

#[test]
fn a_turn_shows_tool_calls_the_plan_and_answers_a_permission_request() {
    use super::permission::PermKey;
    use super::tools::ToolStatus;
    let mut s = joined_v1();
    s.prompt("tools");
    let call = tool_update("tool_call", json!({"toolCallId": "t1", "title": "README.md", "kind": "read", "status": "pending"}));
    assert!(printed(&feed(&mut s, call)).is_empty());
    assert_eq!(s.turn().tools().running().len(), 1);
    assert!(printed(&feed(&mut s, tool_update("tool_call_update", json!({"toolCallId": "t1", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "one\ntwo"}}]})))).is_empty());
    let rendered = s.detailed_transcript().render_lines(80).iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
    assert!(rendered.contains("README.md") && rendered.contains("two"));
    let plan = json!({"entries": [{"content": "a", "status": "completed"}, {"content": "b", "status": "pending"}]});
    assert!(printed(&feed(&mut s, tool_update("plan", plan))).is_empty());
    assert_eq!(s.turn().plan().entries().len(), 2);

    let done = printed(&feed(&mut s, ask_permission(40)));
    assert!(matches!(&done[0], TranscriptEntry::Tool(l) if l.status == ToolStatus::Completed && l.verb == "Read"));
    assert_eq!(done[1], TranscriptEntry::Dim("  one".into()));
    assert_eq!(done[2], TranscriptEntry::Dim("  two".into()));
    assert_eq!(s.state(), SessionState::WaitingForUser { controlling: true, count: 1 });
    assert!(s.permission_key(PermKey::Number(5)).is_empty());
    let answer = sends(&s.permission_key(PermKey::Number(2)));
    assert_eq!(answer[0], json!({"jsonrpc": "2.0", "id": 40,
        "result": {"outcome": {"outcome": "selected", "optionId": "reject"}}}));
    assert_eq!(s.state(), SessionState::Running { controlling: true });

    feed(&mut s, ask_permission(41));
    let cancel = sends(&s.cancel());
    assert_eq!(cancel[0]["result"]["outcome"], json!({"outcome": "cancelled"}));
    assert_eq!(cancel[1]["method"], "session/cancel");
    assert!(s.turn().permission_box().is_none());

    let end = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "cancelled"}})));
    assert!(end.contains(&TranscriptEntry::Plain("  ☐ b".into())));
    assert!(s.turn().plan().entries().is_empty());
}

#[test]
fn a_watching_pane_shows_whom_the_agent_waits_for() {
    let mut s = joined_v1();
    feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {"sessionId": "s1",
        "event": {"type": "controller_changed", "controller": 4, "previous": 3}}}));
    feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {"sessionId": "s1",
        "event": {"type": "permission_requested", "controller": 4, "controllerName": "zed", "toolCall": {"title": "x"}}}}));
    assert_eq!(s.state(), SessionState::WaitingForController { who: "zed".into() });
    assert!(s.turn().permission_box().is_none());
    feed(&mut s, json!({"jsonrpc": "2.0", "method": "_backmux/event", "params": {"sessionId": "s1",
        "event": {"type": "permission_answered", "answeredBy": 4, "outcome": {"outcome": "selected", "optionId": "ok"}}}}));
    assert_eq!(s.state(), SessionState::Idle { controlling: false });
}

#[test]
fn broker_msg_chunks_and_msg_queued_render_in_controller_and_observer() {
    let mut s = joined_v1();
    s.prompt("controller turn");
    // Broker-originated user_message_chunk renders even while prompts_running > 0.
    let msg_chunk = json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "[msg from lead] check build"}},
            "_meta": {"backmux": {"msg": {"id": "a1b2c3", "from": "lead"}}}
        }
    });
    assert!(printed(&feed(&mut s, msg_chunk)).is_empty());
    let flushed = printed(&feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s1", "replayed": false, "event": {"type": "turn_started"}}
    })));
    assert_eq!(flushed[0], TranscriptEntry::Dim("Message from lead".into()));
    assert_eq!(flushed[1], TranscriptEntry::Plain("check build".into()));

    let queued = printed(&feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s1", "replayed": false, "event": {"type": "msg_queued", "id": "d4e5f6", "from": "worker", "position": 2}}
    })));
    assert_eq!(queued[0], TranscriptEntry::Notice("Message from worker queued (position 2).".into()));

    let replayed_q = printed(&feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s1", "replayed": true, "event": {"type": "msg_queued", "id": "d4e5f6", "from": "worker", "position": 2}}
    })));
    assert!(replayed_q.is_empty());
}

#[test]
fn stale_session_id_updates_are_ignored() {
    let mut s = joined_v1();
    let stale = feed(&mut s, update_for("old-session", "agent_message_chunk", "stale\n"));
    assert!(printed(&stale).is_empty());
    let current = feed(&mut s, update_for("s1", "agent_message_chunk", "fresh\n"));
    assert!(!printed(&current).is_empty());
}

#[test]
fn clear_is_refused_while_turn_is_running_and_repeated_cancel_is_idempotent() {
    let mut s = joined_v1();
    s.prompt("work");
    let refused = s.clear_session();
    assert!(sends(&refused).is_empty());
    assert!(printed(&refused).iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("Esc"))));

    let first_cancel = s.cancel();
    assert_eq!(sends(&first_cancel).len(), 1);
    assert!(printed(&first_cancel).is_empty());

    // Second Esc while already cancelling must be a no-op.
    let second_cancel = s.cancel();
    assert!(sends(&second_cancel).is_empty());
    assert!(printed(&second_cancel).is_empty());
}

#[test]
fn session_replaced_event_updates_watcher_session_id() {
    let mut s = Session::new(target(false));
    s.start();
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 2,
        "_meta": {"backmux": {"role": "observer", "sessionId": "s1", "clientId": 5}}}}));
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {"sessionId": "s1",
        "_meta": {"backmux": {"role": "observer"}}}}));
    let out = feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s2", "event": {"type": "session_replaced", "old": "s1", "new": "s2", "sessionId": "s2", "reason": "clear"}}
    }));
    assert!(printed(&out).iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("new session"))));
    // Updates for old s1 are now ignored; updates for s2 are accepted.
    assert!(printed(&feed(&mut s, update_for("s1", "agent_message_chunk", "old\n"))).is_empty());
    assert!(!printed(&feed(&mut s, update_for("s2", "agent_message_chunk", "new\n"))).is_empty());
}

#[test]
fn plain_user_text_starting_with_msg_from_is_not_reformatted() {
    let mut s = joined_v1();
    let plain = json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {
            "sessionId": "s1",
            "update": {"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "[msg from root] literal text"}}
        }
    });
    assert!(printed(&feed(&mut s, plain)).is_empty());
    let flushed = printed(&feed(&mut s, update_for("s1", "agent_message_chunk", "ok\n")));
    assert_eq!(flushed[0], TranscriptEntry::UserMessage("[msg from root] literal text".into()));
}

#[test]
fn pending_clear_queues_prompt_refuses_duplicate_clear_and_accepts_new_commands() {
    let mut s = joined_v1();
    let clear1 = s.clear_session();
    let req_id = sends(&clear1)[0]["id"].as_u64().unwrap();
    // Second /clear while first is pending gets a clear notice, not an agent error.
    let clear2 = s.clear_session();
    assert!(sends(&clear2).is_empty());
    assert!(printed(&clear2).iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("Already starting"))));
    // Prompt submitted while /clear is pending is queued, not sent to old session.
    let queued = s.prompt("hello new session");
    assert!(sends(&queued).is_empty());
    // available_commands_update for the pending new session is accepted before session/new reply.
    feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s2", "update": {"sessionUpdate": "available_commands_update",
            "availableCommands": [{"name": "review", "description": "Review code"}]}}
    }));
    assert_eq!(s.take_commands().unwrap()[0].name, "review");
    // Once session/new replies with s2, queued prompt dispatches to s2!
    let done = feed(&mut s, json!({"jsonrpc": "2.0", "id": req_id, "result": {"sessionId": "s2"}}));
    let sent = sends(&done);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["method"], "session/prompt");
    assert_eq!(sent[0]["params"]["sessionId"], "s2");
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], "hello new session");
}

#[test]
fn agent_error_messages_strip_escape_sequences() {
    let mut s = joined_v1();
    let sent = sends(&s.prompt("boom"));
    let rid = sent[0]["id"].as_u64().unwrap();
    let out = printed(&feed(&mut s, json!({
        "jsonrpc": "2.0", "id": rid,
        "error": {"code": -32000, "message": "\x1b]0;PWNED\x07\u{009B}31mfailed"}
    })));
    let notice_text = out.iter().find_map(|e| match e {
        TranscriptEntry::Notice(t) => Some(t.as_str()),
        _ => None,
    }).unwrap();
    assert!(!notice_text.contains('\x1b') && !notice_text.contains('\x07') && !notice_text.contains('\u{009B}'));
    assert!(notice_text.contains("failed"));
}

#[test]
fn failed_clear_flushes_held_prompts_to_old_session() {
    let mut s = joined_v1();
    let clear = s.clear_session();
    let req_id = sends(&clear)[0]["id"].as_u64().unwrap();
    assert!(sends(&s.prompt("held one")).is_empty());
    let err_out = feed(&mut s, json!({
        "jsonrpc": "2.0", "id": req_id,
        "error": {"code": -32000, "message": "\x1b[31mdisk full"}
    }));
    let notices: Vec<String> = printed(&err_out).into_iter().filter_map(|e| match e {
        TranscriptEntry::Notice(m) => Some(m),
        _ => None,
    }).collect();
    assert!(notices.iter().any(|n| n.contains("Could not start a new session: disk full. The current session continues.")), "{notices:?}");
    let sent = sends(&err_out);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["params"]["sessionId"], "s1");
    assert_eq!(sent[0]["params"]["prompt"][0]["text"], "held one");
}

#[test]
fn watcher_buffers_commands_for_new_session_and_sanitizes_stop_reason_and_option_id() {
    let mut s = Session::new(target(false));
    s.start();
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 2,
        "_meta": {"backmux": {"role": "observer", "sessionId": "s1", "clientId": 5}}}}));
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {"sessionId": "s1",
        "_meta": {"backmux": {"role": "observer"}}}}));
    // Commands for s2 arrive BEFORE session_replaced on watcher (is_clearing() is false).
    feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s2", "update": {"sessionUpdate": "available_commands_update",
            "availableCommands": [{"name": "compact", "description": "Compact"}]}}
    }));
    feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s2", "event": {"type": "session_replaced", "old": "s1", "new": "s2", "sessionId": "s2", "reason": "clear"}}
    }));
    assert_eq!(s.take_commands().unwrap()[0].name, "compact");

    // Sanitized watcher permission_answered optionId and controller stopReason.
    let ans = printed(&feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "_backmux/event",
        "params": {"sessionId": "s2", "event": {"type": "permission_answered", "answeredBy": 4,
            "answeredByName": "\x1b[31malice", "outcome": {"optionId": "\u{009B}32mallow"}}}
    })));
    assert!(ans.iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m == "alice answered a permission request: allow.")));

    let mut ctrl = joined_v1();
    let rid = sends(&ctrl.prompt("go"))[0]["id"].as_u64().unwrap();
    let end = printed(&feed(&mut ctrl, json!({
        "jsonrpc": "2.0", "id": rid, "result": {"stopReason": "\x1b]0;X\x07weird"}
    })));
    assert!(end.iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m == "The turn ended: weird.")));
}

#[test]
fn legacy_model_selection_and_v2_updates_route_cleanly() {
    let mut s = Session::new(target(true));
    s.start();
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 2,
        "_meta": {"backmux": {"role": "controller", "sessionId": "s1", "clientId": 1}}}}));
    feed(&mut s, json!({"jsonrpc": "2.0", "id": 2, "result": {
        "sessionId": "s1",
        "models": {
            "currentModelId": "sonnet-4",
            "availableModels": [
                {"modelId": "sonnet-4", "name": "Sonnet 4"},
                {"modelId": "opus-4", "name": "Opus 4"}
            ]
        },
        "_meta": {"backmux": {"role": "controller"}}
    }}));
    assert_eq!(s.agent_status().model.as_deref(), Some("Sonnet 4"));

    let reqs = sends(&s.set_config_option("model", "opus-4"));
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0]["method"], "session/set_model");
    assert_eq!(reqs[0]["params"]["modelId"], "opus-4");
    let mid = reqs[0]["id"].as_u64().unwrap();
    let reply = printed(&feed(&mut s, json!({"jsonrpc": "2.0", "id": mid, "result": {}})));
    assert!(reply.iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m == "Model: Opus 4")));

    feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s1", "update": {"sessionUpdate": "current_model_update", "currentModelId": "sonnet-4"}}
    }));
    assert_eq!(s.agent_status().model.as_deref(), Some("Sonnet 4"));

    feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s1", "update": {"sessionUpdate": "session_info_update", "title": "\x1b[31mRefactor ACP"}}
    }));
    assert_eq!(s.take_reported_title().as_deref(), Some("Refactor ACP"));

    let compact = printed(&feed(&mut s, json!({
        "jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s1", "update": {"sessionUpdate": "compaction_update", "status": "completed"}}
    })));
    assert!(compact.iter().any(|e| matches!(e, TranscriptEntry::Dim(m) if m == "Context compacted.")));
}

#[path = "session_v2_tests.rs"]
mod lifecycle;

#[test]
fn provider_error_precedes_next_prompt_and_omits_duplicate_diagnostics() {
    for repeated in [false, true] {
        let mut s = joined_v1();
        let id = sends(&s.prompt("try"))[0]["id"].clone();
        let detail = "Provider returned HTTP 429.";
        if repeated {
            feed(&mut s, update("agent_message_chunk", &format!("\n[error] {detail}")));
        }
        s.prompt("next");
        let effects = feed(&mut s, json!({"jsonrpc":"2.0","id":id,
            "error":{"code":-32603,"message":"Internal error","data":{"details":detail}}}));
        let view = format!("{:?}", printed(&effects));
        assert!(!view.contains("Internal error"), "{view}");
        assert_eq!(view.matches("HTTP 429").count(), 1, "{view}");
        assert!(view.find("HTTP 429").unwrap() < view.find("next").unwrap());
        assert_eq!(sends(&effects)[0]["params"]["prompt"][0]["text"], "next");
    }
}
