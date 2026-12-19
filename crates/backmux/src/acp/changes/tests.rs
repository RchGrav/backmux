use super::*;
use serde_json::json;

fn edit(path: &str, old: Option<&str>, new: &str) -> Value {
    json!({"toolCallId": "t", "content": [
            {"type": "content", "content": {"type": "text", "text": "ignored"}},
            {"type": "diff", "path": path, "oldText": old, "newText": new}]})
}

#[test]
fn edits_to_one_file_net_out_from_its_first_old_text() {
    let mut d = SessionDiffs::default();
    d.note(&edit(
        "a.rs",
        Some("one\ntwo\nthree\n"),
        "one\nTWO\nthree\n",
    ));
    d.note(&edit("b.rs", None, "new\n"));
    d.note(&edit(
        "a.rs",
        Some("one\nTWO\nthree\n"),
        "one\nTWO\nthree\nfour\n",
    ));
    let files = d.files();
    assert_eq!(
        files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        ["a.rs", "b.rs"]
    );
    assert_eq!((files[0].diff.added, files[0].diff.removed), (2, 1));
    assert_eq!(files[0].old.as_deref(), Some("one\ntwo\nthree\n"));
    assert_eq!((files[1].diff.added, files[1].diff.removed), (1, 0));
    assert_eq!(files[1].old, None);
    // An edit that undoes the others leaves the file with no change.
    d.note(&edit(
        "a.rs",
        Some("one\nTWO\nthree\nfour\n"),
        "one\ntwo\nthree\n",
    ));
    assert_eq!((d.files()[0].diff.added, d.files()[0].diff.removed), (0, 0));
}

#[test]
fn items_without_a_path_or_new_text_are_skipped() {
    let mut d = SessionDiffs::default();
    d.note(&json!({"content": [{"type": "diff", "oldText": "a"}, {"type": "terminal", "terminalId": "x"}]}));
    d.note(&json!({"status": "completed"}));
    assert!(d.is_empty());
}

#[test]
fn records_completed_edit_tool_calls_without_diff_content_items() {
    let mut d = SessionDiffs::default();
    d.note(&json!({
        "toolCallId": "op1",
        "kind": "edit",
        "status": "in_progress",
        "locations": [{"path": "fib.py"}],
        "rawInput": {"filePath": "fib.py", "content": "def fib(n):\n    return n\n"}
    }));
    assert!(d.is_empty());
    d.note(&json!({
            "toolCallId": "op1",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": "Wrote file successfully."}}]
        }));
    assert_eq!(d.files().len(), 1);
    assert_eq!(d.files()[0].path, "fib.py");
    assert_eq!(d.files()[0].diff.added, 2);
}

fn chunk(path: &str) -> Value {
    json!({"sessionUpdate":"tool_call_content_chunk","toolCallId":"a","content":{
        "type":"diff","changes":[{"path":path,"operation":"modify"}]
    }})
}

#[test]
fn replacement_clears_only_the_originating_tools_changes() {
    let mut d = SessionDiffs::default();
    d.note_in("root", &chunk("/one"));
    d.note_in("child", &chunk("/two"));
    d.note_in("root", &chunk("/three"));
    assert_eq!(d.files().len(), 3);
    d.note_in(
        "root",
        &json!({"sessionUpdate":"tool_call_update","toolCallId":"a","content":[]}),
    );
    assert_eq!(d.files().len(), 1);
    assert_eq!(d.files()[0].path, "/two");
    d.note_in("root", &chunk("/after-clear"));
    d.note_in(
        "child",
        &json!({"sessionUpdate":"tool_call_update","toolCallId":"a","content":null}),
    );
    assert_eq!(d.files().len(), 1);
    assert_eq!(d.files()[0].path, "/after-clear");
}

#[test]
fn quoted_git_paths_patch_hunks_and_metadata_are_distinct() {
    let patch = concat!(
        "diff --git /a file /a file\n--- /a file\t\n+++ /a file\t\n",
        "@@ -2 +2,2 @@ function\n-previous\n+one\n+two\n",
        "@@ -7 +8 @@\n-no\n\\ No newline at end of file\n+yes\n",
        "diff --git /ignored /ignored\nnew file mode 100644\n",
        "--- /dev/null\n+++ \"/\\303\\251\"\n@@ -0,0 +1 @@\n+hello\n",
        "diff --git /ignored /ignored\n--- /old\n+++ /dev/null\n@@ -1 +0,0 @@\n-removed\n",
        "diff --git /unknown /unknown\n--- /unknown\n+++ /unknown\n@@ -1 +1 @@\n-no\n+IGNORE\n"
    );
    let item = json!({"type":"diff","changes":[
        {"path":"/a file","operation":"modify","mimeType":"text/plain"},
        {"path":"/é","operation":"add"},
        {"path":"/old","operation":"delete"},
        {"path":"/new","oldPath":"/from","operation":"move"},
        {"path":"/newdir","oldPath":"/dir","operation":"copy","fileType":"directory"},
        {"path":"/logo","operation":"_touch","fileType":"binary"}],
        "patch":{"format":"git_patch","text":patch}});
    let files = ChangedFile::content(&item);
    assert_eq!(files.len(), 6);
    assert_eq!(files[0].source, Source::GitPatch);
    assert_eq!(files[0].diff.hunks.len(), 2);
    assert_eq!((files[0].diff.added, files[0].diff.removed), (3, 2));
    assert_eq!(files[0].diff.hunks[1].lines[1].new, Some(8));
    assert_eq!(files[1].diff.added, 1);
    assert_eq!(files[2].diff.removed, 1);
    assert_eq!(files[3].source, Source::Metadata);
    assert!(files[3].description().contains("Moved from /from"));
    assert!(files[4].description().contains("Copied from /dir"));
    assert_eq!(files[5].operation_label(), "Changed");
    assert!(files.iter().all(|f| !f.has_text()));
}

#[test]
fn malformed_and_mismatched_patches_cannot_change_the_list() {
    for patch in [
        json!(null),
        json!({"format":"_other","text":"unsupported"}),
        json!({"format":"git_patch","text":"diff --git /a /a\n--- /other\n+++ /a\n@@ -1 +1 @@\n-no\n+yes\n"}),
        json!({"format":"git_patch","text":"diff --git /a /a\n--- /a\n+++ /a\n@@ -1 +1,2 @@\n-no\n+yes\n"}),
        json!({"format":"git_patch","text":format!("diff --git /a /a\n--- /a\n+++ /a\n@@ -{} +1 @@\n-no\n+yes\n",usize::MAX)}),
    ] {
        let mut change = chunk("/a");
        change["content"]["patch"] = patch;
        let mut d = SessionDiffs::default();
        d.note(&change);
        let item = &d.files()[0];
        assert_eq!(item.path, "/a");
        assert_eq!(item.source, Source::Metadata);
        assert!(item.diff.hunks.is_empty());
    }
}

#[test]
fn a_replacement_input_drops_earlier_arguments_and_does_not_create_files_on_failure() {
    let mut d = SessionDiffs::default();
    let call = |patch: Value| {
        let mut u = json!({"sessionUpdate":"tool_call_update","toolCallId":"1"});
        u.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        u
    };
    d.note(&call(
        json!({"kind":"edit","rawInput":{"path":"old","content":"not sent"}}),
    ));
    d.note(&call(
        json!({"rawInput":{"path":"new"},"status":"completed"}),
    ));
    assert_eq!(d.files()[0].path, "new");
    assert_eq!(d.files()[0].source, Source::Metadata);
    d.note(&call(json!({"status":"failed"})));
    assert!(d.is_empty());
}

#[test]
fn sibling_renames_keep_the_source_path_in_the_report() {
    for (path, old, display) in [
        ("/folder/b", "/folder/a", "a"),
        ("/folder/b", "/different/a", "/different/a"),
        (r"C:\dir\b", r"C:\dir\a", "a"),
        (r"/f\b", r"/f\a", r"/f\a"),
    ] {
        let files = ChangedFile::content(&json!({"type":"diff","changes":[
            {"path":path,"oldPath":old,"operation":"move"}]}));
        assert_eq!(files[0].old_path.as_deref(), Some(old));
        assert_eq!(
            files[0].description(),
            format!("Moved from {display} · No text patch")
        );
    }
}

#[test]
fn completed_calls_can_report_unsuccessful_edits() {
    let mut d = SessionDiffs::default();
    for id in ["failed", "ok"] {
        d.note(&json!({"sessionUpdate":"tool_call","toolCallId":id,"kind":"edit",
            "status":"pending","rawInput":{"path":id,"old_text":"before","new_text":"after"}}));
        d.note(&json!({"sessionUpdate":"tool_call_update","toolCallId":id,
            "status":"completed","rawOutput":{"success":id=="ok"}}));
    }
    assert_eq!(d.files().len(), 1);
    let file = &d.files()[0];
    assert_eq!(file.path, "ok");
    assert_eq!(file.old.as_deref(), Some("before"));
    assert_eq!(file.new, "after");
    assert_eq!(file.source, Source::ToolInput);

    d.note(&chunk("/pending"));
    assert_eq!(d.files().len(), 2);
    d.note(&json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"failed"}));
    assert_eq!(d.files().len(), 1);
    d.note(&json!({"sessionUpdate":"tool_call_update","toolCallId":"ok","rawOutput":{"success":false}}));
    assert!(d.is_empty());
}

fn execute(id: &str, raw_input: Value) -> Value {
    json!({"sessionUpdate":"tool_call","toolCallId":id,"kind":"execute","status":"pending","rawInput":raw_input})
}

fn completed(id: &str, raw_output: Value) -> Value {
    json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed","rawOutput":raw_output})
}

#[test]
fn successful_batch_reports_a_real_git_move_but_no_text_patch() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("work tree");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", tmp.path())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {:?}", output.stderr);
        String::from_utf8(output.stdout).unwrap()
    };
    git(&["init", "-q"]);
    std::fs::write(repo.join("old.txt"), "initial\n").unwrap();
    git(&["add", "old.txt"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "fixture",
    ]);
    let command = format!(
        "cd '{}' && git mv old.txt new.txt && cat new.txt",
        repo.display()
    );
    let mut d = SessionDiffs::default();
    let pending = execute("batch", json!({"commands":[command,"git status"]}));
    d.note(&pending);
    assert!(d.is_empty());
    git(&["mv", "old.txt", "new.txt"]);
    let result = std::fs::read_to_string(repo.join("new.txt")).unwrap();
    assert_eq!(
        git(&["diff", "--cached", "--name-status", "-M"]),
        "R100\told.txt\tnew.txt\n"
    );
    d.note(&completed(
        "batch",
        json!([
            {"query":command, "result":result, "success":true},
            {"query":"git status","success":false}
        ]),
    ));
    let [moved] = d.files() else {
        panic!("one move expected")
    };
    assert_eq!(moved.source, Source::Metadata);
    assert_eq!(moved.path, repo.join("new.txt").to_str().unwrap());
    assert_eq!(moved.old_path.as_deref(), repo.join("old.txt").to_str());
    assert_eq!(moved.description(), "Moved from old.txt · No text patch");
    assert!(!moved.has_text());
    assert!(moved.diff.hunks.is_empty());
    assert!(moved.new.is_empty());
}

#[test]
fn a_shell_move_needs_its_own_success_and_an_unambiguous_destination() {
    let query = "git mv old new && cat new";
    let mut d = SessionDiffs::default();
    d.note(&execute("batch", json!({"commands":[query]})));
    for output in [
        json!([{"query":query,"success":false}]),
        json!([{"query":query}]),
        json!([{"query":"git status","success":true}]),
        json!([{"query":query,"success":true,"exitCode":1}]),
        json!({"success":true}),
    ] {
        d.note(&completed("batch", output));
        assert!(d.is_empty());
    }
    for cmd in [
        "git mv old maybe_a_directory",
        "git mv -n old new && cat new",
        "git mv old new && cat another",
        "git mv old new; cat new",
        "git mv old new && cat new || true",
        "echo 'git mv old new && cat new'",
        "backmux msg lead 'I ran git mv old new && cat new'",
        "git mv $path new && cat new",
        "git mv old new && cat new\ntrue",
        "cd other && git mv old new && cat new",
        "git mv ../old new && cat new",
        "git mv [secret:path] new && cat new",
    ] {
        d.note(&execute("bad", json!({"command":cmd})));
        d.note(&completed("bad", json!({"exit_code":0})));
        assert!(d.is_empty(), "{cmd}");
    }
}

#[test]
fn shell_moves_use_call_identity_and_prefer_later_explicit_diffs() {
    let mut d = SessionDiffs::default();
    d.note_in(
        "parent",
        &execute(
            "one",
            json!({"cwd":"/root","cmd":"mv -- 'old file' after && test -f after"}),
        ),
    );
    d.note_in("child", &completed("one", json!({"exit_code":0})));
    assert!(d.is_empty());
    d.note_in("parent", &completed("one", json!({"exit_code":0})));
    assert_eq!(d.files()[0].old_path.as_deref(), Some("/root/old file"));
    assert_eq!(d.files()[0].path, "/root/after");
    d.note_in(
        "parent",
        &json!({"sessionUpdate":"tool_call_update","toolCallId":"one","content":[
        {"type":"diff","path":"/root/after","oldText":"before","newText":"after"}]}),
    );
    assert_eq!(d.files().len(), 1);
    assert_eq!(d.files()[0].source, Source::Text);
    d.note_in(
        "parent",
        &json!({"sessionUpdate":"tool_call_update","toolCallId":"one","status":"failed"}),
    );
    assert!(d.is_empty());
}
