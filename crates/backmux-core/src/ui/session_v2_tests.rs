//! Exercise both orders of the v2 prompt reply and idle transition.
use super::*;

fn event(what: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"_backmux/event","params":{"sessionId":"s1","event":what}})
}

fn state(name: &str) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"state_update","state":name}}})
}

fn joined_v2() -> Session {
    let mut s = Session::new(target(true));
    let first = sends(&s.start());
    let init = &first[0]["params"];
    assert_eq!(init["protocolVersion"], 2);
    assert!(init["info"].is_object() && init["capabilities"].is_object());
    assert!(init.get("clientInfo").is_none());
    let meta = json!({"backmux":{"role":"controller","sessionId":"s1","clientId":3}});
    let join = feed(
        &mut s,
        json!({"id":1,"result":{"protocolVersion":2,"info":{"name":"fixture","version":"2"},
            "capabilities":{"session":{}},"_meta":meta}}),
    );
    assert_eq!(sends(&join)[0]["params"]["replayFrom"]["type"], "start");
    assert!(printed(&join).is_empty());
    feed(&mut s, state("idle"));
    feed(
        &mut s,
        json!({"id":2,"result":{"sessionId":"s1","_meta":meta}}),
    );
    s
}

#[test]
fn withdrawing_one_request_leaves_background_permissions_open() {
    let mut s = joined_v2();
    s.prompt("start");
    feed(&mut s, state("running"));
    for id in ["foreground", "background"] {
        feed(&mut s, json!({"id":id,"method":"session/request_permission","params":{
            "sessionId":"s1","toolCall":{"toolCallId":id},
            "options":[{"optionId":"no","name":"Reject","kind":"reject_once"}]
        }}));
    }
    assert_eq!(s.turn().permission_count(), 2);
    let messages = sends(&s.cancel());
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["method"], "session/cancel");
    assert_eq!(s.turn().permission_count(), 2);
    feed(&mut s, json!({"method":"$/cancel_request","params":{"requestId":"foreground"}}));
    feed(&mut s, state("idle"));
    assert_eq!(s.turn().permission_count(), 1);
    assert_eq!(s.turn().permission_box().unwrap().request_id, "background");
}

#[test]
fn cancel_an_accepted_prompt_and_keep_background_work_visible() {
    let mut s = joined_v2();
    s.prompt("start");
    feed(&mut s, event(json!({"type":"turn_started"})));
    feed(&mut s, json!({"id":3,"result":{"messageId":"m"}}));
    assert!(s.is_turn_running());
    feed(&mut s, state("requires_action"));
    assert_eq!(
        s.state(),
        SessionState::RequiresAction { controlling: true }
    );
    feed(&mut s, state("_unknown"));
    assert_eq!(s.state(), SessionState::Unknown { controlling: true });
    feed(&mut s, state("running"));
    let sent = sends(&s.cancel());
    assert_eq!(sent[0]["method"], "session/cancel");
    assert!(s.is_cancelling());
    assert!(s.cancel().is_empty());
    let mut update = state("idle");
    update["params"]["update"]["stopReason"] = json!("cancelled");
    update["params"]["update"]["background"] = json!([{"type":"terminal","terminalId":"t"}]);
    assert!(printed(&feed(&mut s, update)).contains(&TranscriptEntry::Notice("Interrupted.".into())));
    let end = event(json!({"type":"turn_ended","stopReason":"cancelled"}));
    assert!(feed(&mut s, end).is_empty());
    assert!(!s.is_turn_running() && !s.is_cancelling());
    assert_eq!(
        s.state(),
        SessionState::Background {
            controlling: true,
            count: 1
        }
    );
}

#[test]
fn idle_before_insertion_reply_reports_error_once() {
    let mut s = joined_v2();
    s.prompt("start");
    feed(&mut s, state("running"));
    let mut other = state("idle");
    other["params"]["sessionId"] = json!("child");
    feed(&mut s, other);
    let mut update = state("idle");
    update["params"]["update"]["stopReason"] = json!("error");
    update["params"]["update"]["error"] = json!({"code":-32007,"message":"Test error"});
    let out = printed(&feed(&mut s, update));
    assert!(format!("{out:?}").contains("Test error"));
    let err = event(json!({"type":"turn_ended","stopReason":"error","error":"Test error"}));
    assert!(feed(&mut s, err).is_empty());
    assert!(feed(&mut s, json!({"id":3,"result":{"messageId":"m"}})).is_empty());
    assert!(!s.is_turn_running());
}

#[test]
fn transferred_v1_control_can_cancel_and_queue_for_another_clients_turn() {
    let mut s = joined_v1();
    let change = |who| event(json!({"type":"controller_changed","controller":who}));
    feed(&mut s, change(4));
    feed(&mut s, event(json!({"type":"turn_started"})));
    assert!(s.cancel().is_empty());
    feed(&mut s, change(3));
    assert!(s.prompt("next").is_empty());
    assert_eq!(sends(&s.cancel())[0]["method"], "session/cancel");
    let end = event(json!({"type":"turn_ended","stopReason":"cancelled"}));
    let out = feed(&mut s, end.clone());
    assert_eq!(sends(&out)[0]["params"]["prompt"][0]["text"], "next");
    feed(&mut s, event(json!({"type":"turn_started"})));
    s.prompt("queued");
    feed(&mut s, change(4));
    feed(&mut s, end);
    let out = feed(&mut s, json!({"id":3,"result":{"stopReason":"end_turn"}}));
    assert!(sends(&out).is_empty());
    assert_eq!(s.take_queued().as_deref(), Some("queued"));
}

#[test]
fn never_switch_to_an_unknown_version_or_loop_on_a_mismatch() {
    for supported in [json!(1), json!([1]), json!([2]), json!([3]), json!([])] {
        let mut s = Session::new(target(true));
        s.start();
        let error = |id| json!({"id":id,"error":{"code":-32022,"data":{"supported":supported}}});
        let retry = sends(&feed(&mut s, error(1)));
        if supported != json!(1) && supported != json!([1]) {
            assert!(retry.is_empty());
        } else {
            assert_eq!(retry[0]["params"]["protocolVersion"], 1);
            assert!(retry[0]["params"]["clientCapabilities"].is_object());
            assert!(sends(&feed(&mut s, error(2))).is_empty());
        }
        assert!(s.startup_error_shown());
    }
}

fn message(role: &str, id: &str, content: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":role,"messageId":id,"content":content}}})
}

#[test]
fn reconcile_prompt_by_id_even_if_an_identical_peer_message_arrives_first() {
    use super::super::transcript_view::DetailItem;
    for early in [true, false] {
        let mut s = joined_v2();
        let mut out = printed(&s.prompt("check"));
        let response = json!({"id":3,"result":{"messageId":"local"}});
        let peer = message("user_message", "peer", json!([{"text":"check"}]));
        let local = message("user_message", "local", json!([{"text":"check"}]));
        if early {
            out.extend(printed(&feed(&mut s, response.clone())));
        }
        out.extend(printed(&feed(&mut s, peer)));
        out.extend(printed(&feed(&mut s, local)));
        if !early {
            out.extend(printed(&feed(&mut s, response)));
        }
        out.extend(printed(&feed(&mut s, state("running"))));
        out.extend(printed(&feed(&mut s, state("idle"))));
        let check = TranscriptEntry::UserMessage("check".into());
        assert_eq!(out.iter().filter(|x| **x == check).count(), 2, "{out:?}");
        let items = s.detailed_transcript().items();
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|e| matches!(e, DetailItem::UserPrompt {text,..} if text=="check")));
    }
}

#[test]
fn corrected_answer_discards_unprinted_draft_and_keeps_distinct_roles_and_sanitizers() {
    use super::super::transcript_view::DetailItem;
    let mut s = joined_v2();
    let mut log = Vec::new();
    for m in [
        message("agent_message_chunk", "m", json!({"text":"draft"})),
        message("agent_message", "m", json!([{"text":"final"}])),
        message("agent_message_chunk", "m", json!({"text":"\u{1b}]0;hidden"})),
        message("agent_message_chunk", "n", json!({"text":"second"})),
        message("agent_message_chunk", "m", json!({"text":"secret\u{7}."})),
        message("agent_thought", "m", json!([{"text":"reasoning"}])),
        message("agent_message", "n", Value::Null),
        message("agent_message", "p", json!([{"type":"image","data":"binary"}])),
    ] {
        log.extend(printed(&feed(&mut s, m)));
    }
    let log = format!("{log:?}");
    for word in ["draft", "hidden", "secret", "binary"] {
        assert!(!log.contains(word), "{log}");
    }
    assert!(log.contains("final"));
    assert_eq!(s.detailed_transcript().items(), [
        DetailItem::AgentMessage("final.".into()), DetailItem::AgentMessage("".into()),
        DetailItem::Reasoning("reasoning".into()), DetailItem::AgentMessage("[image]".into())
    ]);
    let rendered = format!("{:?}", s.detailed_transcript().render_lines(35));
    assert!(!rendered.contains("second"));
    assert!(rendered.contains("final."));
}

#[test]
fn tool_chunks_can_start_a_call_and_outlive_the_turn_without_leaving_stale_output() {
    use super::super::transcript_view::DetailItem;
    let mut s = joined_v2();
    feed(&mut s, state("running"));
    let update = |mut data: Value| {
        data["toolCallId"] = json!("tc");
        json!({"method":"session/update","params":{"sessionId":"s1","update":data}})
    };
    let chunk = |item: Value| update(json!({"sessionUpdate":"tool_call_content_chunk","content":item}));
    for text in ["one","two"] {
        feed(&mut s,chunk(json!({"type":"content","content":{"type":"text","text":text}})));
    }
    feed(&mut s, state("idle"));
    assert_eq!(s.turn().tools().running().len(), 1);
    let items = s.detailed_transcript().items();
    assert!(matches!(&items[0], DetailItem::ToolCall {output,..} if output=="onetwo"));
    feed(&mut s, message("user_message","peer",json!([{"text":"what happened?"}])));
    let diff = json!({"type":"diff","path":"sample.rs","newText":"new","oldText":"old"});
    feed(&mut s,chunk(diff));
    assert_eq!(s.turn().diffs().files()[0].new,"new");
    feed(&mut s,update(json!({"sessionUpdate":"tool_call_update","status":"completed","content":null})));
    let items=s.detailed_transcript().items();
    assert_eq!(items.len(), 2);
    assert!(matches!(&items[0], DetailItem::ToolCall {output,..} if output.is_empty()));
}

#[test]
fn permissions_show_the_command_directory_and_support_dismissal_while_idle() {
    use crate::ui::permission::PermKey;
    use crate::ui::input_wrap::display_width;
    let mut s = joined_v2();
    let ask = json!({"id":"a","method":"session/request_permission","params":{
        "sessionId":"worker","title":"Run tests now?", "description":"Check the workspace.",
        "subject":{"type":"command","command":"make test","cwd":"/tmp/測試"},
        "options":[{"kind":"allow_once","name":"Allow once","optionId":"a"}]
    }});
    feed(&mut s, ask);
    let b = s.turn().permission_box().unwrap();
    assert_eq!(b.tool.kind,"execute");
    let rows = b.lines(27);
    let text: Vec<_> = rows.iter().map(|l|l.to_string()).collect();
    assert!(text.iter().all(|line|display_width(line)==27),"{text:?}");
    for expected in ["Session worker","Run tests now?", "Check the workspace.","make test","/tmp/測試","Alt+0"] {
        assert!(text.iter().any(|l|l.contains(expected)), "{text:?}");
    }
    let response=sends(&s.permission_key(PermKey::Number(0)));
    assert_eq!(response[0]["result"]["outcome"]["outcome"],"cancelled");
    assert!(s.turn().permission_box().is_none());
}

fn emit(s:&mut Session,sid:&str,update:Value)->Vec<Effect>{
    feed(s,json!({"method":"session/update","params":{"sessionId":sid,"update":update}}))
}

#[test]
fn parent_and_child_messages_and_calls_keep_independent_ids_and_foreground_states() {
    let mut s=joined_v2();
    emit(&mut s,"s1",json!({"sessionUpdate":"subagent_update","sessionId":"child","title":"Review"}));
    feed(&mut s,state("running"));
    for (sid,answer) in [("child","notes"),("s1","parent")] {
        emit(&mut s,sid,json!({"sessionUpdate":"agent_message","messageId":"id","content":[{"text":answer}]}));
        emit(&mut s,sid,json!({"sessionUpdate":"tool_call_update","toolCallId":"id","kind":"edit",
            "locations":[{"path":format!("{sid}.rs")}],"status":"in_progress"}));
    }
    for sid in ["s1","child"]{
        emit(&mut s,sid,json!({"sessionUpdate":"tool_call_update","toolCallId":"id","status":"completed"}));
    }
    emit(&mut s,"child",json!({"sessionUpdate":"state_update","state":"idle"}));
    assert!(s.is_turn_running());
    assert_eq!(s.turn().diffs().files().len(),2);
    let detail=format!("{:?}",s.detailed_transcript().render_lines(80));
    for word in ["Review","notes","parent","s1.rs","child.rs"]{
        assert!(detail.contains(word),"{detail}");
    }
}

#[test]
fn removing_a_markdown_plan_keeps_a_separate_checklist() {
    let mut s=joined_v2();
    emit(&mut s,"s1",json!({"sessionUpdate":"plan_update","plan":{
        "type":"markdown","planId":"doc","content":"## Build"}}));
    emit(&mut s,"s1",json!({"sessionUpdate":"plan_update","plan":{
        "type":"items","planId":"tasks","entries":[{"content":"Review","status":"in_progress"}]}}));
    assert!(format!("{:?}",s.turn().plan().lines(80)).contains("Build"));
    emit(&mut s,"s1",json!({"sessionUpdate":"plan_removed","planId":"doc"}));
    let live=format!("{:?}",s.turn().plan().lines(80));
    let detail=format!("{:?}",s.detailed_transcript().render_lines(80));
    for display in [live,detail] {assert!(display.contains("Review")&&!display.contains("Build"),"{display}");}
}

#[test]
fn selected_activity_numbers_never_shift_to_another_handle() {
    let mut s=joined_v2();
    for id in ["a","b"] {
        emit(&mut s,"s1",json!({"sessionUpdate":"terminal_update","terminalId":id,"capabilities":{"cancel":{}}}));
    }
    s.activity_command(&[]);
    emit(&mut s,"s1",json!({"sessionUpdate":"terminal_update","terminalId":"a","exitStatus":{"exitCode":0}}));
    assert!(sends(&s.activity_command(&["cancel".into(),"1".into()])).is_empty());
    let request=sends(&s.activity_command(&["cancel".into(),"2".into()]));
    assert_eq!(request[0]["method"],"terminal/cancel");
    assert_eq!(request[0]["params"]["terminalId"],"b");
    emit(&mut s,"s1",json!({"sessionUpdate":"terminal_update","terminalId":"b","capabilities":null}));
    assert!(sends(&s.activity_command(&["cancel".into(),"2".into()])).is_empty());
}
