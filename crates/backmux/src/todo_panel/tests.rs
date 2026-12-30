use super::{TodoAction, TodoPanel, ViewTab};
use crate::api::{self, CallerScope};
use rusqlite::Connection;
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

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
    wait_for_worker(&mut panel);
    assert!(!panel.is_open());
    assert!(panel.status.is_object(), "bar status should be loaded");
    assert!(panel.issues.is_empty(), "closed panel must skip todo.list");
    assert!(
        panel.show_cache.is_empty() && panel.runs_cache.is_empty(),
        "closed panel must skip todo.show/todo.runs"
    );
    let _summary = panel.bar_summary();

    panel.toggle(Some(&proj), None);
    wait_for_worker(&mut panel);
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
    wait_for_worker(&mut panel);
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
    wait_for_worker(&mut panel);
    assert!(panel.show_cache.contains_key(&id2));
    let act = panel.move_selection(1, 20);
    assert!(matches!(act, TodoAction::None));

    // Both cached; sentinel survives revisiting id1 without a DB read.
    let marker = json!("sentinel-cached");
    panel.show_cache.get_mut(&id1).unwrap()["issue"]["title"] = marker.clone();
    let before_loads = panel.worker.detail_loads_executed();
    let act = panel.move_selection(-1, 20);
    assert!(matches!(act, TodoAction::Redraw));
    assert_eq!(panel.selected_id, Some(id1));
    assert_eq!(panel.show_cache[&id1]["issue"]["title"], marker);
    assert_eq!(panel.worker.detail_loads_executed(), before_loads);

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
    wait_for_worker(&mut panel);
    assert_eq!(panel.show_cache[&id1]["issue"]["title"], "Alpha");
    assert_eq!(panel.show_cache[&id1]["issue"]["state"], "In Progress");
    assert!(!panel.show_cache.contains_key(&id2));
}

#[test]
fn rapid_30_scrolls_coalesce_to_single_latest_detail_load() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let mut ids = Vec::new();
    for i in 1..=31 {
        ids.push(create_ticket(&mut host, &format!("Ticket #{i}")));
    }

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    panel.toggle(Some(&proj), None);
    wait_for_worker(&mut panel);
    panel.tab = ViewTab::Issues;
    panel.sync_selection_for_view();
    assert_eq!(panel.selected_id, Some(ids[0]));

    // Hold the worker slot paused while issuing 30 rapid Down keypresses so
    // we deterministically verify all 29 intermediate loads are overwritten/cancelled.
    let before = panel.worker.detail_loads_executed();
    panel.worker.set_paused(true);
    let start = Instant::now();
    for _ in 0..30 {
        let act = panel.handle_key(b"\x1b[B", 24, 90, None);
        assert!(matches!(act, TodoAction::Redraw));
    }
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_millis() < 30,
        "30 rapid scroll keypresses took {elapsed:?}, expected <1 ms/key"
    );
    assert_eq!(panel.selected_id, Some(ids[30]));

    panel.worker.set_paused(false);
    wait_for_worker(&mut panel);
    let executed = panel.worker.detail_loads_executed() - before;
    assert_eq!(
        executed, 1,
        "expected 29 intermediate loads cancelled and exactly 1 latest load executed, got {executed}"
    );
    assert!(panel.show_cache.contains_key(&ids[30]));
    assert!(panel.runs_cache.contains_key(&ids[30]));
    assert_eq!(panel.show_cache[&ids[30]]["issue"]["title"], "Ticket #31");
    assert!(!panel.show_cache.contains_key(&ids[15]));
}

#[test]
fn store_logs_and_runs_writes_do_not_wake_todo_panel() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let _ = create_ticket(&mut host, "Watch scope check");
    let logs = store.join("logs");
    let runs = store.join("runs");
    fs::create_dir_all(&logs).unwrap();
    fs::create_dir_all(&runs).unwrap();

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    panel.toggle(Some(&proj), None);
    wait_for_worker(&mut panel);
    // Drain any initial watcher state.
    let _ = panel.on_ready(0);

    fs::write(logs.join("unrelated.log"), "noisy output\n").unwrap();
    fs::write(runs.join("unrelated.run"), "running\n").unwrap();

    let fds = panel.watch_fds();
    let mut pfds: Vec<libc::pollfd> = fds
        .iter()
        .map(|&fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, 50) };
    assert_eq!(
        rc, 0,
        "store/logs and store/runs writes must not wake TodoPanel"
    );
    assert!(!panel.on_ready(0));
}

#[test]
fn todo_panel_drop_cleanly_joins_worker_thread() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let id1 = create_ticket(&mut host, "Drop join ticket");

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    let exited = panel.worker.exited_flag();
    assert!(!exited.load(Ordering::Acquire));
    panel.toggle(Some(&proj), None);
    panel.load_detail(id1);
    drop(panel);
    assert!(
        exited.load(Ordering::Acquire),
        "TodoPanel::drop must join its background worker cleanly before returning"
    );
}

#[test]
fn ro_db_coordinates_sqlite_lock_with_concurrent_writers_without_sqlite_busy() {
    use super::ro_db::RoDb;
    use crate::project::Project;

    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let id1 = create_ticket(&mut host, "Concurrent ticket");
    let scope = Project::resolve(&proj).unwrap().scope;

    let store_reader = store.clone();
    let proj_reader = proj.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_r = std::sync::Arc::clone(&stop);
    let reader = std::thread::spawn(move || {
        let mut ro = RoDb::new(store_reader, proj_reader, scope);
        let mut reads = 0usize;
        while !stop_r.load(Ordering::Acquire) || reads < 20 {
            let (show, _) = ro.load_detail(id1).expect("RoDb read should succeed");
            assert_eq!(show["issue"]["id"], id1);
            reads += 1;
            if reads >= 200 {
                break;
            }
        }
        reads
    });

    // Hammer concurrent non-WAL Journal::open writers (`busy_timeout(0)`).
    for i in 0..40 {
        let upd = host
            .call(
                "todo.update",
                json!({ "id": id1, "action": "comment", "note": format!("concurrent note {i}") }),
                None,
            )
            .unwrap();
        assert_eq!(
            upd.body["status"], "ok",
            "concurrent writer hit error on iter {i}: {}",
            upd.body
        );
    }
    stop.store(true, Ordering::Release);
    let reads = reader.join().unwrap();
    assert!(
        reads >= 20,
        "expected >=20 concurrent RoDb reads, got {reads}"
    );
}

#[test]
fn ro_db_masks_vault_secrets_searches_event_notes_and_drops_unlinked_handle() {
    use super::ro_db::RoDb;
    use crate::project::Project;
    use crate::vault::Vault;

    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let secret = "sk-ant-topsecret-9876543210-abcdef";
    let reply = host
        .call(
            "todo.create",
            json!({
                "title": "Investigate token issue",
                "state": "Todo",
                "note": format!("Captured raw secret {secret} and unique-note-needle")
            }),
            None,
        )
        .unwrap();
    assert_eq!(reply.body["status"], "ok");
    let id = reply.body["data"]["issue"]["id"].as_i64().unwrap();

    // Add secret to Vault AFTER the ticket was already stored.
    let mut vault = Vault::open(store.join("vault")).unwrap();
    vault.set("anthropic-api-key", secret).unwrap();

    let scope = Project::resolve(&proj).unwrap().scope;
    let mut ro = RoDb::new(store.clone(), proj.clone(), scope.clone());
    let (show, _runs) = ro.load_detail(id).expect("RoDb detail load");
    let serialized = serde_json::to_string(&show).unwrap();
    assert!(
        !serialized.contains(secret),
        "RoDb leaked Vault secret in detail: {serialized}"
    );

    // Duplicate search must match `issue_events.note` AND mask secrets.
    let dups = ro
        .search_duplicates("unique-note-needle")
        .expect("RoDb duplicate search");
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0]["id"], id);
    assert!(!serde_json::to_string(&dups).unwrap().contains(secret));

    // Unlinking the DB must close the cached Connection cleanly.
    assert!(ro.is_connected());
    let db_file = store.join("tasks").join(format!("{scope}.sqlite"));
    fs::remove_file(&db_file).unwrap();
    assert!(ro.load_detail(id).is_none());
    assert!(!ro.is_connected());
}

#[test]
fn multi_lane_todo_worker_preserves_refresh_and_preview_without_clobbering() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut host = open_operator_host(&store, &proj);
    let id1 = create_ticket(&mut host, "Lane Alpha");
    let id2 = create_ticket(&mut host, "Lane Beta");

    let mut panel = TodoPanel::new(store.clone(), Some(proj.clone()));
    panel.toggle(Some(&proj), None);
    wait_for_worker(&mut panel);
    panel.tab = ViewTab::Issues;
    panel.sync_selection_for_view();
    assert_eq!(panel.selected_id, Some(id1));

    // Pause worker and submit jobs on 3 distinct lanes: Refresh, Preview, Detail.
    panel.worker.set_paused(true);
    panel.refresh();
    let _ = panel.trigger_action("preview");
    assert_eq!(
        panel.preview_text.as_deref(),
        Some("Loading prompt preview…")
    );
    panel.load_detail(id2);
    panel.worker.set_paused(false);

    // Drain until all 3 lanes complete: none should clobber another or strand Preview.
    let wfd = panel.worker.wake_fd();
    let mut pfd = libc::pollfd {
        fd: wfd,
        events: libc::POLLIN,
        revents: 0,
    };
    for _ in 0..8 {
        if panel.show_cache.contains_key(&id2)
            && panel.preview_text.as_deref() != Some("Loading prompt preview…")
        {
            break;
        }
        let rc = unsafe { libc::poll(&mut pfd, 1, 5000) };
        assert_eq!(rc, 1, "expected wake pipe readiness across multi-lane jobs");
        let _ = panel.on_ready(0);
    }
    assert!(
        panel.show_cache.contains_key(&id2),
        "Detail lane must not be clobbered by Refresh/Preview"
    );
    assert_ne!(
        panel.preview_text.as_deref(),
        Some("Loading prompt preview…"),
        "Preview lane must not be stranded by Refresh/Detail"
    );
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
    assert_eq!(uv, 3);

    let missing_origin: i64 = conn
        .query_row(
            "SELECT count(*) FROM issue_events WHERE origin_store_id IS NULL OR origin_seq IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(missing_origin, 0);

    let total_events: i64 = conn
        .query_row(
            "SELECT count(*) FROM issue_events WHERE issue=?",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(total_events, 2);
}

#[test]
fn usage_summary_keeps_every_token_count_at_supported_detail_widths() {
    let (_dir, store, proj) = setup_store_and_project();
    let mut panel = TodoPanel::new(store, Some(proj));
    panel.status = json!({"burn":{"window_sec":300,"billed_usage":{
        "team_tokens_per_min":1200.0,"total_tokens":6000,
        "input_tokens":4000,"output_tokens":2000,"cached_tokens":1234,
        "reasoning_tokens":567
    }}});
    for width in [44, 64, 83] {
        let mut lines = Vec::new();
        panel.append_usage_detail(&mut lines, 1, width);
        let summary = lines
            .iter()
            .skip(1)
            .take_while(|(line, _, _)| line.starts_with("  "));
        let mut text = String::new();
        for (line, _, _) in summary {
            assert!(unicode_width::UnicodeWidthStr::width(line.as_str()) <= width);
            text.push_str(line);
            text.push(' ');
        }
        for expected in ["1200.0", "6000", "4000", "2000", "1234", "567"] {
            assert!(
                text.contains(expected),
                "missing {expected} at width {width}: {text}"
            );
        }
    }
}
