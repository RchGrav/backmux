use super::{TodoAction, TodoPanel, ViewTab};
use crate::api::{self, CallerScope};
use rusqlite::Connection;
use serde_json::json;
use std::fs;
use std::path::Path;

fn setup_store_and_project() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::DirBuilderExt;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let proj = dir.path().join("proj");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    fs::create_dir_all(proj.join(".git")).unwrap();
    (dir, store, proj)
}

fn open_operator_host(store: &Path, proj: &Path) -> api::Host {
    api::Host::open(api::Config {
        session_id: "mux-todo-test".into(),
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

fn create_ticket(host: &mut api::Host, title: &str) -> i64 {
    let reply = host
        .call(
            "todo.create",
            json!({ "title": title, "state": "Todo" }),
            None,
        )
        .unwrap();
    assert_eq!(reply.body["status"], "ok", "create failed: {}", reply.body);
    reply.body["data"]["issue"]["id"].as_i64().unwrap()
}

#[test]
fn closed_panel_skips_detail_and_list_until_opened() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let id1 = create_ticket(&mut host, "First ticket");
    let id2 = create_ticket(&mut host, "Second ticket");
    assert!(id1 > 0 && id2 > id1);

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    assert!(!panel.is_open());
    assert!(panel.status.is_object(), "bar status should be loaded");
    assert!(panel.issues.is_empty(), "closed panel must skip todo.list");
    assert!(
        panel.show_cache.is_empty() && panel.runs_cache.is_empty(),
        "closed panel must skip todo.show/todo.runs"
    );
    let _summary = panel.bar_summary();

    panel.toggle(Some(&proj), None);
    assert!(panel.is_open());
    assert_eq!(panel.issues.len(), 2);
    assert!(panel.show_cache.contains_key(&id1));
    assert!(panel.runs_cache.contains_key(&id1));
}

#[test]
fn move_selection_clamps_uses_cache_and_refresh_invalidates() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let id1 = create_ticket(&mut host, "Alpha");
    let id2 = create_ticket(&mut host, "Beta");

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    panel.toggle(Some(&proj), None);
    panel.tab = ViewTab::Issues;
    panel.sync_selection_for_view();
    assert_eq!(panel.selected_id, Some(id1));
    assert_eq!(panel.list_sel, 0);

    // Clamped at top returns None without reloading.
    let act = panel.move_selection(-1, 20);
    assert!(matches!(act, TodoAction::None));

    // Move to second ticket, then clamped at bottom returns None.
    let act = panel.move_selection(1, 20);
    assert!(matches!(act, TodoAction::Redraw));
    assert_eq!(panel.selected_id, Some(id2));
    let act = panel.move_selection(1, 20);
    assert!(matches!(act, TodoAction::None));

    // Both cached; sentinel survives revisiting id1 without a DB read.
    let marker = json!("sentinel-cached");
    panel.show_cache.get_mut(&id1).unwrap()["issue"]["title"] = marker.clone();
    let act = panel.move_selection(-1, 20);
    assert!(matches!(act, TodoAction::Redraw));
    assert_eq!(panel.selected_id, Some(id1));
    assert_eq!(panel.show_cache[&id1]["issue"]["title"], marker);

    // External update + refresh() clears cache and fetches updated ticket.
    let upd = host
        .call(
            "todo.update",
            json!({ "id": id1, "action": "state", "state": "In Progress" }),
            None,
        )
        .unwrap();
    assert_eq!(upd.body["status"], "ok", "update failed: {}", upd.body);
    panel.refresh();
    assert_eq!(panel.show_cache[&id1]["issue"]["title"], "Alpha");
    assert_eq!(panel.show_cache[&id1]["issue"]["state"], "In Progress");
    assert!(!panel.show_cache.contains_key(&id2));
}

#[test]
fn schema_user_version_fast_path_preserves_event_origin_columns() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let created = host
        .call(
            "issue.create",
            json!({ "title": "Origin test", "priority": "normal" }),
            None,
        )
        .unwrap();
    assert_eq!(created.body["status"], "ok", "create: {}", created.body);
    let id = created.body["data"]["issue"]["id"].as_i64().unwrap();

    let shown = host.call("todo.show", json!({ "id": id }), None).unwrap();
    assert_eq!(shown.body["status"], "ok", "show: {}", shown.body);

    let updated = host
        .call(
            "issue.update",
            json!({ "id": id, "action": "investigate", "note": "checked" }),
            None,
        )
        .unwrap();
    assert_eq!(updated.body["status"], "ok", "update: {}", updated.body);

    let db_path = fs::read_dir(store.join("tasks"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().and_then(|s| s.to_str()) == Some("sqlite"))
        .expect("sqlite db exists");
    let conn = Connection::open(db_path).unwrap();
    let uv: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(uv, 1);

    let missing_origin: i64 = conn
        .query_row(
            "SELECT count(*) FROM issue_events WHERE origin_store_id IS NULL OR origin_seq IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(missing_origin, 0);

    let total_events: i64 = conn
        .query_row("SELECT count(*) FROM issue_events WHERE issue=?", [id], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(total_events, 2);
}
