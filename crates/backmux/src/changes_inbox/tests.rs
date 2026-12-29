use crate::diff::{DiffLine, FileDiff, Hunk, LineKind};

use super::model::{AgentChanges, TrackedFile};
use super::ui::{ChangesInbox, FileMode, InboxAction, InboxView};

fn sample_inbox_in_file_view() -> (tempfile::TempDir, ChangesInbox) {
    let dir = tempfile::tempdir().unwrap();
    let mut inbox = ChangesInbox::new(dir.path().to_path_buf());
    let mut lines = Vec::new();
    for i in 1..=60 {
        lines.push(DiffLine {
            kind: if i % 2 == 0 {
                LineKind::Added
            } else {
                LineKind::Context
            },
            old: if i % 2 == 0 { None } else { Some(i) },
            new: Some(i),
            text: format!("WARN connection retry attempt={i} host=db.internal"),
        });
    }
    let file = TrackedFile {
        display_path: "src/lib.rs".into(),
        abs_path: dir.path().join("src/lib.rs"),
        previous_path: None,
        old: Some("before line 1\nbefore line 2\n".into()),
        updated: false,
        excerpt: false,
        live_after: "after line 1\nafter line 2\n".into(),
        on_disk: true,
        report: None,
        operation: "modified",
        diff: FileDiff {
            added: 30,
            removed: 0,
            hunks: vec![Hunk {
                old_start: 1,
                old_len: 30,
                new_start: 1,
                new_len: 60,
                lines,
            }],
        },
    };
    inbox.toggle(None);
    inbox.agents = vec![AgentChanges {
        broker_id: "b1".into(),
        title: "worker".into(),
        harness: "codex".into(),
        cwd: dir.path().to_path_buf(),
        running: true,
        last_ts_ms: 1,
        revision: 1,
        added: 30,
        removed: 0,
        files: vec![file],
    }];
    inbox.view = InboxView::File {
        broker_id: "b1".into(),
        path: "src/lib.rs".into(),
        mode: FileMode::Diff,
    };
    (dir, inbox)
}

#[test]
fn visible_file_rows_cache_avoids_recompute_on_scroll_and_invalidates_on_changes() {
    let (_dir, mut inbox) = sample_inbox_in_file_view();
    // Initial render builds the cache once.
    let _ = inbox.render(24, 80);
    assert_eq!(inbox.visible_rows_recomputes, 1);

    // 30 Up/Down presses must hit the cache with zero recomputations.
    for _ in 0..20 {
        assert!(matches!(
            inbox.handle_key(b"\x1b[B", 24, None),
            InboxAction::Redraw
        ));
    }
    for _ in 0..10 {
        assert!(matches!(
            inbox.handle_key(b"\x1b[A", 24, None),
            InboxAction::Redraw
        ));
    }
    let _ = inbox.render(24, 80);
    assert_eq!(
        inbox.visible_rows_recomputes, 1,
        "scrolling and re-rendering must reuse cached visible_file_rows"
    );

    // Excluding a similar pattern invalidates the cache once, then scrolls stay cached.
    inbox.handle_key(b" ", 24, None);
    let after_exclude = inbox.visible_rows_recomputes;
    assert_eq!(after_exclude, 2);
    for _ in 0..5 {
        inbox.handle_key(b"\x1b[B", 24, None);
    }
    assert_eq!(inbox.visible_rows_recomputes, after_exclude);

    // Switching mode (Before) invalidates once.
    inbox.handle_key(b"b", 24, None);
    assert_eq!(inbox.visible_rows_recomputes, after_exclude + 1);
    let _ = inbox.render(24, 80);
    assert_eq!(inbox.visible_rows_recomputes, after_exclude + 1);

    // Filtering invalidates on query edit, then stays cached while scrolling.
    inbox.handle_key(b"/", 24, None);
    inbox.handle_key(b"before", 24, None);
    inbox.handle_key(b"\r", 24, None);
    let after_filter = inbox.visible_rows_recomputes;
    assert_eq!(inbox.list_len(), 2);
    inbox.handle_key(b"\x1b[B", 24, None);
    assert_eq!(inbox.visible_rows_recomputes, after_filter);

    // Clearing filter + exclusions invalidates cleanly.
    inbox.handle_key(b"c", 24, None);
    assert_eq!(inbox.visible_rows_recomputes, after_filter + 1);
}
