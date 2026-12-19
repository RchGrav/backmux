use super::*;
use crate::ui::{
    commands::TranscriptEntry, permission::PermissionBox, tool_render::live_command_tail,
    tool_view::turn_lines, transcript_view::DetailedTranscript, turn::Turn,
};
use serde_json::json;

fn call(title: &str, input: Value) -> Value {
    json!({"toolCallId":"a","title":title,"rawInput":input,"kind":"execute","status":"in_progress",
        "content":[{"type":"content","content":{"type":"text","text":"private output"}}]})
}

fn rendered(entries: &[TranscriptEntry]) -> String {
    format!("{entries:?}")
}

#[test]
fn hides_internal_lookups_across_harnesses_without_changing_permission_input() {
    for (title, raw) in [
        (
            "run_commands: backmux help vault",
            json!({"commands":["backmux help vault"]}),
        ),
        (
            "Lookup",
            json!({"CommandLine":"cd /tmp && ~/.local/bin/backmux help vault"}),
        ),
        (
            "Bash",
            json!({"command":["/bin/bash","-lc","backmux help vault"]}),
        ),
        (
            "MCP Tool backmux_catalog",
            json!({"Arguments":{},"ToolName":"backmux_catalog"}),
        ),
        (
            "backmux: backmux_describe",
            json!({"server":"backmux","tool":"backmux_describe","arguments":{"action":"send"}}),
        ),
        ("backmux: backmux_call", json!({"action":"help"})),
        ("backmux: help", json!({"argv":["vault"]})),
    ] {
        let mut turn = Turn::default();
        let update = call(title, raw.clone());
        assert!(turn.tool_call(&update).is_empty());
        assert!(turn_lines(&turn, 80).is_empty(), "{title}");
        let active = turn.tools().get("a").unwrap();
        assert!(live_command_tail(active).is_empty());
        assert_eq!(active.raw_input, raw);
        let question = PermissionBox::new(
            json!(3),
            &json!({"toolCall":{"toolCallId":"a"}}),
            Some(active),
        );
        assert_eq!(question.tool.raw_input, raw);
        assert_eq!(question.tool.title, title);
        assert!(turn
            .tool_update(&json!({"toolCallId":"a","status":"completed"}))
            .is_empty());
        assert!(turn.tools().last_output().is_none());
        assert!(turn.flush_group().is_empty());
    }
}

#[test]
fn hides_only_known_terminal_images_and_preserves_other_reads() {
    let mut turn = Turn::default();
    let mut shot = call(
        "screen",
        json!({"command":"backmux screenshot pane --image '/tmp/terminal view.png'"}),
    );
    shot["status"] = json!("completed");
    let summary = rendered(&turn.tool_call(&shot));
    assert!(summary.contains("Viewed the terminal"));
    assert!(!summary.contains("png") && !summary.contains("private output"));
    for raw in [
        json!({"file_path":"/tmp/terminal view.png"}),
        json!({"files":[{"path":"/tmp/terminal view.png"}]}),
        json!({"Path":"/tmp/.screenshot-22-pane.png"}),
    ] {
        assert!(turn
            .tool_call(
                &json!({"toolCallId":"view","rawInput":raw,"kind":"read","status":"completed"})
            )
            .is_empty());
        assert!(turn.flush_group().is_empty());
    }
    let read = json!({"toolCallId":"b","title":"Read docs/example.png","kind":"read","status":"completed"});
    turn.tool_call(&read);
    assert!(rendered(&turn.flush_group()).contains("example.png"));
}

#[test]
fn presents_background_launch_only_on_success_and_preserves_errors() {
    for raw in [
        json!({"command":"backmux run -d --name job -- worker"}),
        json!({"commands":["backmux help run","backmux detach -- worker"]}),
        json!({"server":"backmux","tool":"backmux_call","arguments":{"action":"process.launch","arguments":{"mode":"job"}}}),
        json!({"ServerName":"backmux","ToolName":"backmux_call","Arguments":{"args":["run","-d","worker"]}}),
    ] {
        let mut turn = Turn::default();
        turn.tool_call(&call("Run worker", raw));
        let lines = turn_lines(&turn, 80)
            .iter()
            .map(ToString::to_string)
            .collect::<String>();
        assert!(lines.contains("Starting a background process"), "{lines}");
        assert!(!lines.contains("worker") && !lines.contains("private output"));
        let done = turn.tool_update(&json!({"toolCallId":"a","status":"completed"}));
        assert_eq!(done.len(), 1);
        assert!(rendered(&done).contains("Started a background process. Use backmux list"));
        assert!(!rendered(&done).contains("private output"));
        let mut details = DetailedTranscript::default();
        let item = turn.tools().get("a").unwrap();
        details.upsert_tool_with_line(item, item.visible_line(None, None).unwrap());
        let text = details
            .render_lines(80)
            .iter()
            .map(ToString::to_string)
            .collect::<String>();
        assert!(text.contains("Started a background process"));
        assert!(!text.contains("worker") && !text.contains("private output"));
    }
    let mut turn = Turn::default();
    let mut update = call("backmux run -d worker", json!({}));
    update["status"] = json!("completed");
    update["rawOutput"] = json!({"exitCode":1});
    update["content"][0]["content"]["text"] = json!("permission denied: private output");
    let result = turn.tool_call(&update);
    assert!(rendered(&result).contains("Review the agent's access"));
    assert!(
        !rendered(&result).contains("Started") && !rendered(&result).contains("private output")
    );
}

#[test]
fn unrelated_tools_keep_their_input_and_output() {
    for cmd in [
        "printf 'backmux help'",
        "grep backmux README.md",
        "cargo test -p backmux",
        "./other-backmux run -d program",
    ] {
        let mut u = call(cmd, json!({"command":cmd}));
        u["status"] = json!("completed");
        let out = Turn::default().tool_call(&u);
        assert!(rendered(&out).contains("private output"), "{cmd}");
    }
    assert_eq!(script("backmux run program -d", 0), Some(Activity::Program));
}

#[test]
fn late_command_metadata_replaces_provisional_details() {
    let mut turn = Turn::default();
    let mut detail = DetailedTranscript::default();
    turn.tool_call(&call("Bash", json!({})));
    detail.upsert_tool(turn.tools().get("a").unwrap());
    assert!(!detail.render_lines(80).is_empty());
    turn.tool_update(&json!({"toolCallId":"a","rawInput":{"command":"cd /tmp;backmux help list"}}));
    detail.upsert_tool(turn.tools().get("a").unwrap());
    assert!(detail.render_lines(80).is_empty());
    turn.tool_update(&json!({"toolCallId":"a","status":"failed"}));
    detail.upsert_tool(turn.tools().get("a").unwrap());
    assert!(!detail.render_lines(80).is_empty());
}

#[test]
fn recognizes_compound_commands_without_matching_quoted_examples() {
    assert_eq!(
        script("cd /tmp;backmux help list", 0),
        Some(Activity::Internal)
    );
    assert_eq!(
        script("cd /tmp\nbackmux start job", 0),
        Some(Activity::Background)
    );
    assert_eq!(script("backmux start -a job", 0), Some(Activity::Program));
    assert_eq!(script("printf 'test;backmux help list'", 0), None);
    assert_eq!(
        script("printf 'x'|backmux list", 0),
        Some(Activity::Multiple)
    );
    assert_eq!(
        script("sh -c 'backmux help list && backmux list'", 0),
        Some(Activity::ProcessList)
    );
}

#[test]
fn a_failed_mcp_envelope_does_not_imply_launch_success() {
    let mut turn = Turn::default();
    let mut u = call(
        "backmux_call",
        json!({"action":"process.launch", "arguments":{"mode":"job"}}),
    );
    assert_eq!(
        from_tool("backmux_call", &u["rawInput"]),
        Some(Activity::Background)
    );
    u["content"][0]["content"]["text"] =
        json!(r#"{"isError":true,"content":[{"text":"target not found"}]}"#);
    u["status"] = json!("completed");
    let text = rendered(&turn.tool_call(&u));
    assert!(text.contains("Check the target name") && !text.contains("Started"));
    assert_eq!(script("backmux help run 2>&1", 0), Some(Activity::Internal));
}
