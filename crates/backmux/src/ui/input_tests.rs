//! Unit tests for readline line editing, per-folder persistent history,
//! `Ctrl-R` reverse search, `?` shortcuts panel, `Ctrl-S` stash/restore,
//! `\`+Enter, and queued-prompt pull-back / immediate send.

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;

use super::history::{
    history_path, load_folder_history, sanitize_history_entry, save_folder_history,
    MAX_HISTORY_ENTRIES,
};
use super::input::InputState;
use super::input_edit::StashOutcome;
use super::input_wrap::display_width;
use super::reverse_search::{ReverseSearch, SearchAction};
use super::session::{Effect, Session, SessionTarget};
use super::shortcuts_panel::ShortcutsPanel;

fn type_str(inp: &mut InputState, s: &str) {
    for c in s.chars() {
        inp.insert_char(c);
    }
}

fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, mods)
}

#[test]
fn editing_and_multiline_cursor() {
    let mut inp = InputState::new();
    assert!(inp.is_empty());
    type_str(&mut inp, "hello");
    inp.insert_newline();
    type_str(&mut inp, "world");
    assert_eq!(inp.line_count(), 2);
    assert_eq!(inp.text(), "hello\nworld");
    assert_eq!(inp.cursor(), (1, 5));

    inp.move_up();
    assert_eq!(inp.cursor(), (0, 5));
    inp.backspace();
    assert_eq!(inp.text(), "hell\nworld");

    inp.move_down();
    inp.move_home();
    inp.backspace();
    assert_eq!(inp.line_count(), 1);
    assert_eq!(inp.text(), "hellworld");
}

#[test]
fn history_walks_back_and_restores_draft() {
    let mut inp = InputState::new();
    type_str(&mut inp, "first");
    assert_eq!(inp.submit().as_deref(), Some("first"));
    type_str(&mut inp, "second");
    assert_eq!(inp.submit().as_deref(), Some("second"));
    type_str(&mut inp, "draft");
    inp.move_up();
    assert_eq!(inp.text(), "second");
    inp.move_up();
    assert_eq!(inp.text(), "first");
    inp.move_up();
    assert_eq!(inp.text(), "first");
    inp.move_down();
    assert_eq!(inp.text(), "second");
    inp.move_down();
    assert_eq!(inp.text(), "draft");
}

#[test]
fn esc_esc_clears_non_empty_input() {
    let mut inp = InputState::new();
    assert!(!inp.press_esc());
    type_str(&mut inp, "abc");
    assert!(!inp.press_esc());
    assert_eq!(inp.text(), "abc");
    assert!(inp.press_esc());
    assert!(inp.is_empty());
}

#[test]
fn esc_resets_when_interrupted_by_typing() {
    let mut inp = InputState::new();
    inp.insert_char('a');
    assert!(!inp.press_esc());
    inp.insert_char('b');
    assert!(!inp.press_esc());
    assert_eq!(inp.text(), "ab");
    assert!(inp.press_esc());
    assert!(inp.is_empty());
}

#[test]
fn unicode_editing_respects_char_boundaries() {
    let mut inp = InputState::new();
    type_str(&mut inp, "aé中");
    assert_eq!(inp.cursor_char_col(), 3);
    inp.move_left();
    inp.backspace();
    assert_eq!(inp.text(), "a中");
}

#[test]
fn ctrl_k_and_ctrl_u_kill_current_line_and_push_to_kill_ring() {
    let mut inp = InputState::new();
    type_str(&mut inp, "alpha beta");
    inp.insert_newline();
    type_str(&mut inp, "gamma delta");
    // Cursor at end of line 1; move left 5 ("delta") and kill to end.
    for _ in 0..5 {
        inp.move_left();
    }
    inp.kill_to_end();
    assert_eq!(inp.text(), "alpha beta\ngamma ");

    // Ctrl-U kills only start of line 1 to cursor, leaving line 0 untouched.
    inp.kill_to_start();
    assert_eq!(inp.text(), "alpha beta\n");

    // Ctrl-Y yanks most recent kill ("gamma "), Alt-Y cycles to "delta".
    inp.yank();
    assert_eq!(inp.text(), "alpha beta\ngamma ");
    assert!(inp.yank_pop());
    assert_eq!(inp.text(), "alpha beta\ndelta");
    // Cycling again wraps back to "gamma ".
    assert!(inp.yank_pop());
    assert_eq!(inp.text(), "alpha beta\ngamma ");
    // Moving cursor cancels yank-pop chain.
    inp.move_left();
    assert!(!inp.yank_pop());
}

#[test]
fn ctrl_w_alt_b_alt_f_alt_d_and_undo() {
    let mut inp = InputState::new();
    type_str(&mut inp, "one two three");
    inp.kill_word_back();
    assert_eq!(inp.text(), "one two ");

    // Alt-B moves backward by word.
    inp.move_word_back();
    assert_eq!(inp.cursor(), (0, 4));
    // Alt-D deletes "two" forward.
    inp.kill_word_forward();
    assert_eq!(inp.text(), "one  ");

    // Undo restores "two", then second undo restores "three".
    assert!(inp.undo());
    assert_eq!(inp.text(), "one two ");
    assert!(inp.undo());
    assert_eq!(inp.text(), "one two three");

    // Alt-B twice then Alt-F moves cleanly across words.
    inp.move_home();
    inp.move_word_forward();
    assert_eq!(inp.cursor(), (0, 3));
    inp.move_word_forward();
    assert_eq!(inp.cursor(), (0, 7));
    inp.move_word_back();
    assert_eq!(inp.cursor(), (0, 4));
}

#[test]
fn backslash_enter_inserts_newline() {
    let mut inp = InputState::new();
    type_str(&mut inp, "line one\\");
    assert!(inp.ends_with_backslash_at_cursor());
    inp.backslash_newline();
    type_str(&mut inp, "line two");
    assert_eq!(inp.text(), "line one\nline two");
    assert!(!inp.ends_with_backslash_at_cursor());
}

#[test]
fn ctrl_s_stash_and_restore_survives_submit() {
    let mut inp = InputState::new();
    assert_eq!(inp.stash_or_restore(), StashOutcome::NoOp);
    type_str(&mut inp, "wip prompt");
    assert_eq!(inp.stash_or_restore(), StashOutcome::Stashed);
    assert!(inp.is_empty());
    assert!(inp.has_stash());

    // Submit another quick prompt; stash remains available.
    type_str(&mut inp, "quick");
    assert_eq!(inp.submit().as_deref(), Some("quick"));
    assert!(inp.has_stash());

    // Ctrl-S on empty input restores stash.
    assert_eq!(inp.stash_or_restore(), StashOutcome::Restored);
    assert_eq!(inp.text(), "wip prompt");
    assert!(!inp.has_stash());
}

#[test]
fn per_folder_history_persists_with_0600_sanitizes_and_refuses_symlinks() {
    let tmp = std::env::temp_dir().join(format!("bm-hist-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let store = tmp.join("store");
    let dir_a = tmp.join("proj_a");
    let dir_b = tmp.join("proj_b");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();

    // Control-sequence sanitization strips CSI/OSC/C0 while keeping \n and \t.
    let dirty = "hello \x1b[31mred\x1b[0m \x1b]0;pwn\x07world\x00\nline2\tok";
    assert_eq!(sanitize_history_entry(dirty), "hello red world\nline2\tok");

    save_folder_history(&store, &dir_a, &[dirty.to_string(), "second".to_string()]).unwrap();
    save_folder_history(&store, &dir_b, &["other folder".to_string()]).unwrap();

    let path_a = history_path(&store, &dir_a);
    let mode = fs::metadata(&path_a).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    let dir_mode = fs::metadata(store.join("history")).unwrap().permissions().mode() & 0o777;
    assert_eq!(dir_mode, 0o700);

    let loaded_a = load_folder_history(&store, &dir_a);
    assert_eq!(loaded_a, vec!["hello red world\nline2\tok", "second"]);
    let loaded_b = load_folder_history(&store, &dir_b);
    assert_eq!(loaded_b, vec!["other folder"]);

    // Bounded to MAX_HISTORY_ENTRIES.
    let many: Vec<String> = (0..(MAX_HISTORY_ENTRIES + 25))
        .map(|i| format!("entry-{i}"))
        .collect();
    save_folder_history(&store, &dir_a, &many).unwrap();
    let bounded = load_folder_history(&store, &dir_a);
    assert_eq!(bounded.len(), MAX_HISTORY_ENTRIES);
    assert_eq!(bounded.first().map(String::as_str), Some("entry-25"));
    assert_eq!(
        bounded.last().map(String::as_str),
        Some(format!("entry-{}", MAX_HISTORY_ENTRIES + 24).as_str())
    );

    // Symlink target is refused on both save and load (O_NOFOLLOW).
    let decoy = tmp.join("decoy.txt");
    fs::write(&decoy, "\"decoy\"\n").unwrap();
    let path_b = history_path(&store, &dir_b);
    fs::remove_file(&path_b).unwrap();
    symlink(&decoy, &path_b).unwrap();
    assert!(save_folder_history(&store, &dir_b, &["x".into()]).is_err());
    assert!(load_folder_history(&store, &dir_b).is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn reverse_search_cycles_matches_accepts_and_cancels_cleanly() {
    let mut inp = InputState::new();
    inp.set_history(vec![
        "deploy staging".into(),
        "run tests".into(),
        "deploy prod".into(),
    ]);
    type_str(&mut inp, "current draft");
    inp.move_left();
    let saved_cur = inp.cursor();

    let mut rs = ReverseSearch::default();
    rs.open(&inp);
    assert!(rs.is_active());
    assert_eq!(rs.current_match(inp.history()), Some("deploy prod"));

    // Typing "deploy" matches newest ("deploy prod").
    for c in "deploy".chars() {
        assert_eq!(
            rs.handle_key(key(KeyCode::Char(c), KeyModifiers::NONE), inp.history()),
            SearchAction::Stay
        );
    }
    assert_eq!(rs.current_match(inp.history()), Some("deploy prod"));

    // Ctrl-R cycles to older match ("deploy staging").
    assert_eq!(
        rs.handle_key(key(KeyCode::Char('r'), KeyModifiers::CONTROL), inp.history()),
        SearchAction::Stay
    );
    assert_eq!(rs.current_match(inp.history()), Some("deploy staging"));

    // Render fits width cleanly.
    let lines = rs.render_lines(inp.history(), 80);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].to_string().contains("(reverse-i-search)'deploy': deploy staging"));

    // Esc cancels and restores saved text and cursor.
    assert_eq!(
        rs.handle_key(key(KeyCode::Esc, KeyModifiers::NONE), inp.history()),
        SearchAction::Cancel {
            saved_text: "current draft".into(),
            saved_cursor: saved_cur,
        }
    );
    assert!(!rs.is_active());

    // Tab accepts into input; Enter accepts and runs.
    rs.open(&inp);
    rs.handle_key(key(KeyCode::Char('t'), KeyModifiers::NONE), inp.history());
    assert_eq!(
        rs.handle_key(key(KeyCode::Tab, KeyModifiers::NONE), inp.history()),
        SearchAction::AcceptToInput(Some("run tests".into()))
    );

    rs.open(&inp);
    rs.handle_key(key(KeyCode::Char('p'), KeyModifiers::NONE), inp.history());
    assert_eq!(
        rs.handle_key(key(KeyCode::Enter, KeyModifiers::NONE), inp.history()),
        SearchAction::AcceptAndRun(Some("deploy prod".into()))
    );
}

#[test]
fn shortcuts_panel_toggles_and_fits_80_and_120_columns() {
    let mut panel = ShortcutsPanel::default();
    assert!(!panel.is_open());
    panel.toggle();
    assert!(panel.is_open());

    for width in [80u16, 120u16] {
        let lines = panel.render_lines(width);
        assert!(lines.len() <= 14, "too tall for 24-row terminal: {}", lines.len());
        let joined: String = lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n");
        assert!(joined.contains("Ctrl-K"));
        assert!(joined.contains("Ctrl-R"));
        assert!(joined.contains("Ctrl-S"));
        assert!(joined.contains("Ctrl-Z"));
        for line in &lines {
            assert!(
                display_width(&line.to_string()) <= usize::from(width),
                "line exceeded {width} cols: {}",
                line
            );
        }
    }

    assert!(panel.handle_key(key(KeyCode::Char('?'), KeyModifiers::NONE)));
    assert!(!panel.is_open());
    panel.toggle();
    assert!(panel.handle_key(key(KeyCode::Esc, KeyModifiers::NONE)));
    assert!(!panel.is_open());
}

#[test]
fn session_queued_prompts_pull_back_and_send_now() {
    let mut s = Session::new(SessionTarget {
        broker_id: "b1".into(),
        harness: "agy".into(),
        cwd: "/tmp".into(),
        machine: None,
        want_control: true,
        client_name: "test".into(),
        desired_policy: None,
    });
    let _ = s.start();
    s.handle_line(
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "protocolVersion": 1,
                "_meta": {"backmux": {"sessionId": "s1", "clientId": 1, "role": "controller"}}
            }
        })
        .to_string(),
    );
    s.handle_line(&json!({"jsonrpc": "2.0", "id": 2, "result": {"_meta": {"backmux": {"role": "controller"}}}}).to_string());

    // First prompt runs; second and third are queued.
    let _ = s.prompt("first");
    assert!(s.is_running());
    let _ = s.prompt("queued one");
    let _ = s.prompt("queued two");
    assert_eq!(s.queued().len(), 2);

    // Up pull-back drains queued prompts for editing.
    assert_eq!(s.take_queued().as_deref(), Some("queued one\nqueued two"));
    assert!(s.queued().is_empty());

    // Re-queue and verify Ctrl-Enter (`send_queued_now`) cancels active v1 turn.
    let _ = s.prompt("edited queued");
    let effects = s.send_queued_now(None);
    assert!(effects.iter().any(|e| matches!(e, Effect::Send(v) if v["method"] == "session/cancel")));
    assert_eq!(s.queued().len(), 1);
}
