//! Unit tests for tool-call tracking, grouping, sanitization, and cancellation.

use super::*;
use serde_json::json;

fn text_content(t: &str) -> Value {
    json!([{"type": "content", "content": {"type": "text", "text": t}}])
}

#[test]
fn a_running_tool_call_updates_in_place_and_prints_once_on_finish() {
    let mut t = Tools::default();
    let start = t.call(&json!({
        "toolCallId": "t1", "title": "README.md", "kind": "read", "status": "pending",
        "locations": [{"path": "README.md", "line": 3}]
    }));
    assert!(start.is_empty());
    assert_eq!(t.running().len(), 1);
    assert_eq!(t.running()[0].status, ToolStatus::Pending);
    assert!(t.update(&json!({"toolCallId": "t1", "status": "in_progress"})).is_empty());
    assert_eq!(t.running()[0].status, ToolStatus::InProgress);
    assert_eq!(t.running()[0].working_label(), "Reading README.md");
    let out = t.update(&json!({
        "toolCallId": "t1", "status": "completed",
        "content": text_content("one\ntwo\nthree\nfour\nfive")
    }));
    assert!(out.is_empty());
    let flushed = t.flush_group();
    assert!(t.running().is_empty());
    assert_eq!(
        flushed[0],
        TranscriptEntry::Tool(ToolLine {
            status: ToolStatus::Completed,
            verb: "Read".into(),
            title: "README.md".into(),
            location: Some("README.md:3".into()),
        })
    );
    assert_eq!(flushed[1], TranscriptEntry::Dim("  one".into()));
    assert_eq!(flushed[3], TranscriptEntry::Dim("  three".into()));
    assert_eq!(flushed[4], TranscriptEntry::Dim("  … +2 lines (Ctrl-O)".into()));
    assert_eq!(
        t.last_output(),
        Some(&("README.md".to_string(), "one\ntwo\nthree\nfour\nfive".to_string()))
    );
}

#[test]
fn consecutive_completed_reads_group_and_duplicate_locations_are_omitted() {
    let mut t = Tools::default();
    t.set_paths(PathBuf::from("/home/rich/proj"), Some(PathBuf::from("/home/rich")));
    let call = ToolCall::from_update(&json!({
        "toolCallId": "d1", "title": "Read /home/rich/proj/src/a.rs", "kind": "read", "status": "completed",
        "locations": [{"path": "/home/rich/proj/src/a.rs"}]
    }));
    let line = call.line_for(t.cwd(), t.home());
    assert_eq!(line.title, "Read src/a.rs");
    assert_eq!(line.location, None);
    for i in 1..=30 {
        assert!(t.call(&json!({
            "toolCallId": format!("r{i}"), "title": format!("Read f{i}.c"), "kind": "read", "status": "completed"
        })).is_empty());
    }
    assert_eq!(t.pending_group().len(), 30);
    let flushed = t.flush_group();
    assert_eq!(flushed.len(), 1);
    assert_eq!(
        flushed[0],
        TranscriptEntry::Tool(ToolLine {
            status: ToolStatus::Completed,
            verb: String::new(),
            title: "Read 30 files".into(),
            location: None,
        })
    );
}

#[test]
fn execute_and_edit_calls_are_never_grouped() {
    let mut t = Tools::default();
    let e1 = t.call(&json!({"toolCallId": "x1", "title": "make", "kind": "execute", "status": "completed"}));
    assert_eq!(e1.len(), 1);
    let e2 = t.call(&json!({"toolCallId": "x2", "title": "make test", "kind": "execute", "status": "completed"}));
    assert_eq!(e2.len(), 1);
    let ed1 = t.call(&json!({"toolCallId": "ed1", "title": "Edit a.rs", "kind": "edit", "status": "completed"}));
    assert_eq!(ed1.len(), 1);
    assert!(t.pending_group().is_empty());
}

#[test]
fn late_update_or_repeated_id_in_pending_group_updates_in_place() {
    let mut t = Tools::default();
    assert!(t.call(&json!({"toolCallId": "r1", "title": "Read a.rs", "kind": "read", "status": "completed"})).is_empty());
    assert!(t.call(&json!({"toolCallId": "r2", "title": "Read b.rs", "kind": "read", "status": "completed"})).is_empty());
    // Late update to r1 while still in pending_group must not create a phantom entry.
    assert!(t.update(&json!({"toolCallId": "r1", "content": text_content("late body")})).is_empty());
    // Repeated call with same id r2 updates in place instead of growing group to 3.
    assert!(t.call(&json!({"toolCallId": "r2", "title": "Read b2.rs", "kind": "read", "status": "completed"})).is_empty());
    assert_eq!(t.pending_group().len(), 2);
    assert!(t.running().is_empty());
    assert_eq!(t.get("r2").unwrap().title, "Read b2.rs");
    let flushed = t.flush_group();
    assert_eq!(flushed.len(), 1);
    assert_eq!(
        flushed[0],
        TranscriptEntry::Tool(ToolLine {
            status: ToolStatus::Completed,
            verb: String::new(),
            title: "Read 2 files".into(),
            location: None,
        })
    );
}

#[test]
fn cancelled_tool_call_is_not_printed_again_on_late_completion() {
    let mut t = Tools::default();
    assert!(t.call(&json!({"toolCallId": "c1", "title": "sleep 60", "kind": "execute", "status": "in_progress"})).is_empty());
    let cancelled = t.cancel_running();
    assert_eq!(cancelled.len(), 1);
    assert!(matches!(&cancelled[0], TranscriptEntry::Tool(l) if l.status == ToolStatus::Cancelled));
    // Late completion after Esc must not emit a duplicate line.
    let late = t.update(&json!({"toolCallId": "c1", "status": "completed"}));
    assert!(late.is_empty(), "late update after cancel must not reprint: {late:?}");
}

#[test]
fn execute_command_paths_are_preserved_verbatim() {
    let mut t = Tools::default();
    t.set_paths(PathBuf::from("/work/proj"), Some(PathBuf::from("/home/rich")));
    let call = ToolCall::from_update(&json!({
        "toolCallId": "cmd1", "title": "cd /tmp && rm -rf /work/build", "kind": "execute", "status": "completed"
    }));
    let line = call.line_for(t.cwd(), t.home());
    assert_eq!(line.title, "cd /tmp && rm -rf /work/build");
}

#[test]
fn a_title_that_starts_with_the_verb_is_not_repeated() {
    let call = ToolCall::from_update(&json!({"toolCallId": "x", "title": "Run tests", "kind": "execute"}));
    assert_eq!(call.line().verb, "");
    let call = ToolCall::from_update(&json!({
        "toolCallId": "x", "title": "cargo test", "kind": "execute",
        "rawInput": {"command": "cargo test"}
    }));
    assert_eq!(call.line().verb, "Run");
    assert_eq!(call.subject().as_deref(), Some("cargo test"));
}

#[test]
fn diff_and_terminal_content_render_inline() {
    let call = ToolCall::from_update(&json!({
        "toolCallId": "e", "title": "a.rs", "kind": "edit", "status": "completed",
        "content": [
            {"type": "diff", "path": "a.rs", "oldText": "a\nb\nc\n", "newText": "a\nB\nB2\nc\n"},
            {"type": "terminal", "terminalId": "term-1"}
        ]
    }));
    let entries = call.entries(None, None);
    assert_eq!(entries[1], TranscriptEntry::Dim("  ⎿ +2 −1 a.rs".into()));
    assert_eq!(entries.last(), Some(&TranscriptEntry::Dim("  ⎿ terminal term-1".into())));
}

#[test]
fn turn_end_flushes_running_calls_and_a_later_end_prints_again() {
    let mut t = Tools::default();
    assert!(t.call(&json!({"toolCallId": "t1", "title": "x", "status": "in_progress"})).is_empty());
    let flushed = t.flush();
    assert!(matches!(&flushed[0], TranscriptEntry::Tool(l) if l.status == ToolStatus::InProgress));
    assert!(t.running().is_empty());
    assert!(t.update(&json!({"toolCallId": "t1", "title": "y"})).is_empty());
    let out = t.update(&json!({"toolCallId": "t1", "status": "failed"}));
    assert!(matches!(&out[0], TranscriptEntry::Tool(l) if l.status == ToolStatus::Failed && l.title == "y"));
}

#[test]
fn patches_preserve_omitted_fields_clear_nulls_and_merge_metadata_by_key() {
    let mut t = Tools::default();
    t.update(&json!({"toolCallId":"x", "kind":"execute", "status":"paused",
        "locations":[{"path":"script"}], "rawInput":{"command":"make"},
        "_meta":{"a":{"nested":1},"b":true,"c":3},"capabilities":{"cancel":{}}}));
    for text in ["alpha", " \u{1b}[3", "1mbeta\u{1b}[0m"] {
        t.update(&json!({"toolCallId":"x","sessionUpdate":"tool_call_content_chunk",
            "_meta":{"chunk":true},"content":{"type":"content","content":{"type":"text","text":text}}}));
    }
    let c = t.get("x").unwrap();
    assert_eq!(c.status,ToolStatus::Paused);
    assert!(c.cancellable);
    assert_eq!(c.working_label(),"Paused · tool call");
    assert_eq!(t.last_output().unwrap().1, "alpha beta");
    t.update(&json!({"toolCallId":"x","content":text_content("after"),
        "_meta":{"a":{"value":"ok"},"b":null}}));
    let c = t.get("x").unwrap();
    assert_eq!(c.metadata,json!({"a":{"value":"ok"},"c":3}));
    assert_eq!(c.output_text(),"after");
    assert_eq!(c.subject().as_deref(),Some("make"));
    t.update(&json!({"toolCallId":"x","kind":null,"status":null,"locations":null,
        "rawInput":null,"content":null,"_meta":null,"capabilities":null}));
    let c = t.get("x").unwrap();
    assert_eq!(c.status,ToolStatus::Pending);
    assert!(!c.cancellable && c.metadata.is_null());
    assert_eq!(c.subject(),None);
    assert!(c.content.is_empty() && t.last_output().is_none());
}

#[test]
fn title_prefix_may_end_inside_a_multibyte_character() {
    let call=ToolCall::from_update(&json!({"toolCallId":"u","kind":"read","title":"résumé 🐝.md"}));
    assert_eq!(call.working_label(),"Reading résumé 🐝.md");
    let call=ToolCall::from_update(&json!({"toolCallId":"v","kind":"read","title":"資料の索引.md"}));
    assert_eq!(call.working_label(),"Reading 資料の索引.md");
}
