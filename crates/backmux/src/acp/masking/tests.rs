use super::*;

const SECRET: &str = "vault-example-42";

fn output() -> Output {
    Output::new(Arc::new(
        SecretMasker::from_pairs([("test", SECRET)]).unwrap(),
    ))
}

fn event(session: &str, update: Value) -> Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}})
}

fn text(session: &str, id: &str, content: &str) -> Value {
    event(
        session,
        json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"type":"text","text":content}}),
    )
}

fn terminal(bytes: &[u8]) -> Value {
    event(
        "s",
        json!({"sessionUpdate":"terminal_output_chunk","terminalId":"t","data":BASE64_STANDARD.encode(bytes)}),
    )
}

fn data(v: &Value) -> Vec<u8> {
    BASE64_STANDARD
        .decode(v["params"]["update"]["data"].as_str().unwrap())
        .unwrap()
}

#[test]
fn interleaved_sessions_and_messages_do_not_share_a_credential_prefix() {
    let mut mask = output();
    let mut send = |event| {
        let (before, msg) = mask.prepare(event);
        assert!(before.is_empty());
        msg["params"]["update"]["content"]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_eq!(send(text("s", "a", "Here is vau")), "Here is ");
    assert_eq!(send(text("s", "b", "lt-example-42")), "lt-example-42");
    assert_eq!(send(text("child", "a", "lt-example-42")), "lt-example-42");
    assert_eq!(send(text("s", "a", "lt-example-42.")), "[secret:test].");
    assert!(mask.finish().is_empty());
}

#[test]
fn a_permission_request_is_forwarded_before_a_pending_prefix_finishes() {
    let mut mask = output();
    let first = text("s", "m", "save v");
    let permission =
        json!({"jsonrpc":"2.0","id":2,"method":"session/request_permission","params":{}});
    assert_eq!(
        mask.prepare(first).1["params"]["update"]["content"]["text"],
        "save "
    );
    assert_eq!(mask.prepare(permission.clone()), (vec![], permission));
    let done = json!({"id":1,"result":{"stopReason":"end_turn"}});
    assert_eq!(
        mask.messages(done.clone()).collect::<Vec<_>>(),
        [text("s", "m", "v"), done]
    );
    assert!(mask.finish().is_empty());
}

#[test]
fn terminal_bytes_cross_independent_base64_and_utf8_boundaries() {
    let raw = format!("→\x1b[31m{SECRET}\r\n✓");
    let expected = "→\x1b[31m[secret:test]\r\n✓";
    for n in 1..=raw.len() {
        let mut mask = output();
        let mut bytes = vec![];
        for chunk in raw.as_bytes().chunks(n) {
            for msg in mask.messages(terminal(chunk)) {
                bytes.extend(data(&msg));
            }
        }
        for tail in mask.finish() {
            bytes.extend(data(&tail));
        }
        assert_eq!(bytes, expected.as_bytes(), "chunk size {n}");
    }
}

#[test]
fn terminal_snapshots_replace_prior_bytes_and_continue_in_new_chunks() {
    let mut mask = output();
    assert_eq!(data(&mask.prepare(terminal(b"ok vaul")).1), b"ok ");
    let snapshot = event(
        "s",
        json!({"sessionUpdate":"terminal_update","terminalId":"t",
      "output":{"data":BASE64_STANDARD.encode("new vault-")}}),
    );
    let (before, replacement) = mask.prepare(snapshot);
    assert!(before.is_empty());
    assert_eq!(
        replacement["params"]["update"]["output"]["data"],
        BASE64_STANDARD.encode("new ")
    );
    assert_eq!(
        data(&mask.prepare(terminal(b"example-42!v")).1),
        b"[secret:test]!"
    );
    let exit = event(
        "s",
        json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}),
    );
    let (before, end) = mask.prepare(exit.clone());
    assert_eq!(before, [terminal(b"v")]);
    assert_eq!(end, exit);
    assert!(mask.finish().is_empty());
}

#[test]
fn a_new_mask_projects_the_same_message_and_terminal_across_saved_pages() {
    use crate::acp::event_log::{EventDir, EventLog, Segment};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("events");
    let mut log = EventLog::open(&path, Arc::default()).unwrap();
    log.append(
        EventDir::Broker,
        json!({"type":"session_started","sessionId":"s"}),
    )
    .unwrap();
    let clear = format!("before ✓ {SECRET} after {SECRET}!");
    for (index, ch) in clear.chars().enumerate() {
        if index == 14 {
            for _ in 0..130 {
                log.append(EventDir::A2c, text("child", "m", "unrelated"))
                    .unwrap();
            }
        }
        let c = ch.to_string();
        for event in [text("s", "m", &c), terminal(c.as_bytes())] {
            log.append(EventDir::A2c, event).unwrap();
        }
    }
    drop(log);
    let active = output();
    let mut segment = Segment::open(&path).unwrap().unwrap();
    let mut records = vec![];
    segment
        .stream(0, |r| {
            records.push(r);
            true
        })
        .unwrap();
    for limit in [1, 2, 3, 8, 11, 19, 64, 127, 500] {
        let mut message = String::new();
        let mut terminal = Vec::new();
        for page in records.chunks(limit) {
            let mut visible = page.to_vec();
            let more = page.last().unwrap().seq < records.last().unwrap().seq;
            history::project(&mut segment, active.masker(), &mut visible, more).unwrap();
            for (record, original) in visible.iter().zip(page) {
                assert_eq!((record.seq, record.ts_ms), (original.seq, original.ts_ms));
                let params = &record.msg["params"];
                if params["sessionId"] != "s" {
                    assert_eq!(record.msg, original.msg);
                } else if params["update"]["sessionUpdate"] == "agent_message_chunk" {
                    message.push_str(params["update"]["content"]["text"].as_str().unwrap());
                } else {
                    terminal.extend(data(&record.msg));
                }
            }
        }
        let expected = clear.replace(SECRET, "[secret:test]");
        assert_eq!(message, expected, "page size {limit}");
        assert_eq!(terminal, expected.as_bytes(), "page size {limit}");
    }
}

#[test]
fn tool_text_spans_updates_but_a_snapshot_starts_new_content() {
    let mut mask = output();
    let item = |s: &str| json!({"type":"content","content":{"type":"text","text":s}});
    let chunk = |s: &str| {
        event(
            "s",
            json!({"sessionUpdate":"tool_call_content_chunk","toolCallId":"a","content":item(s)}),
        )
    };
    let snapshot = event(
        "s",
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","content":[item("new vau")]}),
    );
    assert_eq!(mask.prepare(chunk("ok vault-")).1, chunk("ok "));
    let out = mask.prepare(snapshot).1;
    assert_eq!(out["params"]["update"]["content"][0], item("new "));
    assert_eq!(
        mask.prepare(chunk("lt-example-42 and v")).1,
        chunk("[secret:test] and ")
    );
    let done = event(
        "s",
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"completed"}),
    );
    assert_eq!(mask.prepare(done.clone()), (vec![chunk("v")], done));
}
