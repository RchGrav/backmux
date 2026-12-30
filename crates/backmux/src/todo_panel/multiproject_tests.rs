//! Unit tests for `TodoPanel::switch_project`, keyboard/mouse Project Switcher,
//! in-panel project registration, and Ops Agent Economy Leaderboard (#159).
use super::{EditorMode, HitTarget, TodoAction, TodoPanel, ViewTab};
use crate::api::{self, CallerScope};
use serde_json::json;
use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

fn wait_for_worker(panel: &mut TodoPanel) {
    let wfd = panel.worker.wake_fd();
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, 5000) };
    assert_eq!(rc, 1, "expected wake pipe readiness on TodoPanel worker");
    assert!(
        panel.on_ready(0),
        "expected on_ready to apply worker result"
    );
}

fn open_operator_host(store: &Path, proj: &Path) -> api::Host {
    api::Host::open(api::Config {
        session_id: "mux-todo-mp-test".into(),
        store_dir: store.to_path_buf(),
        control: true,
        verbs: vec!["acp".into(), "manager".into(), "run".into(), "stop".into()],
        caller: CallerScope {
            operator: true,
            local_account: true,
            cwd: Some(proj.to_path_buf()),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn todo_panel_switch_project_retargets_live_and_isolates_tickets() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let proj_a = dir.path().join("alpha");
    let proj_b = dir.path().join("beta");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    fs::create_dir_all(proj_a.join(".git")).unwrap();
    fs::create_dir_all(proj_b.join(".git")).unwrap();

    let mut host_a = open_operator_host(&store, &proj_a);
    let mut host_b = open_operator_host(&store, &proj_b);
    let r_a = host_a
        .call(
            "todo.create",
            json!({ "title": "Alpha task", "state": "Todo" }),
            None,
        )
        .unwrap();
    assert_eq!(r_a.body["status"], "ok");
    let id_a = r_a.body["data"]["issue"]["id"].as_i64().unwrap();

    let r_b1 = host_b
        .call(
            "todo.create",
            json!({ "title": "Beta task one", "state": "Todo" }),
            None,
        )
        .unwrap();
    let r_b2 = host_b
        .call(
            "todo.create",
            json!({ "title": "Beta task two", "state": "Todo" }),
            None,
        )
        .unwrap();
    assert_eq!(r_b1.body["status"], "ok");
    assert_eq!(r_b2.body["status"], "ok");

    let mut panel = TodoPanel::new(store.clone(), Some(proj_a.clone()));
    wait_for_worker(&mut panel);
    panel.toggle(Some(&proj_a), None);
    wait_for_worker(&mut panel);

    assert_eq!(panel.active_project_name(), "alpha");
    assert_eq!(panel.issues.len(), 1);
    assert_eq!(panel.issues[0]["title"], "Alpha task");
    assert!(panel.show_cache.contains_key(&id_a));

    // Render header badge and verify clickable HitTarget::ProjectSwitcher on row 0.
    let frame = panel.render(22, 90);
    assert!(frame.title.contains("alpha"), "{}", frame.title);
    assert!(
        frame
            .spans
            .iter()
            .any(|s| s.row == 0 && s.hit == Some(HitTarget::ProjectSwitcher)),
        "expected clickable ProjectSwitcher badge on row 0"
    );

    // Press 'P' -> open Project Switcher, press '+' -> type proj_b path -> Enter to register & switch!
    let act = panel.handle_key(b"P", 22, 90, None);
    assert!(matches!(act, TodoAction::Redraw));
    assert!(matches!(
        panel.editor,
        EditorMode::ProjectSwitcher { adding: false, .. }
    ));

    let act = panel.handle_key(b"+", 22, 90, None);
    assert!(matches!(act, TodoAction::Redraw));
    assert!(matches!(
        panel.editor,
        EditorMode::ProjectSwitcher { adding: true, .. }
    ));

    let path_str = proj_b.to_string_lossy();
    let _ = panel.handle_key(path_str.as_bytes(), 22, 90, None);
    let act = panel.handle_key(b"\r", 22, 90, None);
    assert!(matches!(act, TodoAction::Redraw));
    assert_eq!(panel.editor, EditorMode::None);
    assert_eq!(panel.active_project_name(), "beta");

    wait_for_worker(&mut panel);
    assert_eq!(panel.issues.len(), 2);
    assert_eq!(panel.issues[0]["title"], "Beta task one");
    assert_eq!(panel.issues[1]["title"], "Beta task two");

    // Switch back to Project A via mouse click on row 0 badge + Enter on 'alpha' (index 0).
    let act = panel.handle_mouse(0, 0, 2, false, 22, 90);
    assert!(matches!(act, TodoAction::Redraw));
    assert!(matches!(panel.editor, EditorMode::ProjectSwitcher { .. }));
    let _ = panel.handle_key(b"\x1b[A", 22, 90, None); // move to top ('alpha')
    let act = panel.handle_key(b"\r", 22, 90, None);
    assert!(matches!(act, TodoAction::Redraw));
    wait_for_worker(&mut panel);

    assert_eq!(panel.active_project_name(), "alpha");
    assert_eq!(panel.issues.len(), 1);
    assert_eq!(panel.issues[0]["title"], "Alpha task");
}

#[cfg(feature = "ai")]
#[test]
fn todo_panel_ops_tab_renders_persona_honor() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let proj = dir.path().join("gamma");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    fs::create_dir_all(proj.join(".git")).unwrap();

    let mut host = open_operator_host(&store, &proj);
    let reinc = host
        .call(
            "persona.reincarnate",
            json!({ "run_id": "run159", "name": "cobalt_compass", "seed": 42 }),
            None,
        )
        .unwrap();
    assert_eq!(reinc.body["status"], "ok", "{}", reinc.body);
    let pid = reinc.body["data"]["persona"]["persona_id"]
        .as_str()
        .unwrap()
        .to_string();
    {
        let ledger = crate::personas::store::PersonaStore::open(&store, true).unwrap();
        ledger.db.execute("UPDATE personas SET total_coins=26,evaluated_tickets=1,last_review_score=5 WHERE persona_id=?1", [&pid]).unwrap();
    }

    let mut panel = TodoPanel::new(store, Some(proj.clone()));
    panel.toggle(Some(&proj), None);
    wait_for_worker(&mut panel);
    assert!(!panel.leaderboard.is_empty());

    let _ = panel.handle_key(b"6", 26, 100, None); // ViewTab::Ops
    assert_eq!(panel.tab, ViewTab::Ops);
    let frame = panel.render(26, 100);
    let rendered: String = frame
        .spans
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        rendered.contains("Agent Honor & Persona Leaderboard"),
        "{rendered}"
    );
    assert!(rendered.contains("5/5"), "{rendered}");
    assert!(rendered.contains("26.0"), "{rendered}");
}
