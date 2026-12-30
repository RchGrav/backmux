use super::*;
use rusqlite::ffi;
use std::ffi::{c_int, c_uint, c_void};

#[derive(Default, Debug)]
struct Work {
    steps: i64,
    scans: i64,
    statements: usize,
}
unsafe extern "C" fn trace(
    event: c_uint,
    ctx: *mut c_void,
    stmt: *mut c_void,
    _: *mut c_void,
) -> c_int {
    if event == ffi::SQLITE_TRACE_PROFILE as c_uint {
        let work = &mut *ctx.cast::<Work>();
        work.steps += i64::from(ffi::sqlite3_stmt_status(
            stmt.cast(),
            ffi::SQLITE_STMTSTATUS_VM_STEP,
            0,
        ));
        work.scans += i64::from(ffi::sqlite3_stmt_status(
            stmt.cast(),
            ffi::SQLITE_STMTSTATUS_FULLSCAN_STEP,
            0,
        ));
        work.statements += 1;
    }
    0
}
fn measured_help(rows: usize) -> (Work, i32) {
    let tmp = tempfile::tempdir().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    store
        .transaction(|| {
            let mut p = store
                .db
                .prepare(
                    "INSERT INTO personas(persona_id,display_name,status,created_ms,updated_ms)
            VALUES(?1,?2,'retired',1,1)",
                )
                .unwrap();
            let mut l = store
                .db
                .prepare(
                    "INSERT INTO persona_active_leases(run_id,persona_id,node_id,started_ms)
            VALUES(?1,?2,'node',1)",
                )
                .unwrap();
            for i in 0..rows {
                let id = format!("ag_{i:012x}");
                p.execute(params![id, format!("worker_{i}")]).unwrap();
                l.execute(params![format!("{i:012x}"), id]).unwrap();
            }
            Ok(())
        })
        .unwrap();
    drop(store);
    let store = PersonaStore::open_readonly(tmp.path()).unwrap().unwrap();
    let mut work = Box::<Work>::default();
    unsafe {
        ffi::sqlite3_trace_v2(
            store.db.handle(),
            ffi::SQLITE_TRACE_PROFILE as c_uint,
            Some(trace),
            (&mut *work as *mut Work).cast(),
        );
    }
    let card = read_help_card_with_note_ids(
        &store,
        Some(&format!("{:012X}", rows - 1)),
        None,
        &["scope:test".into(), "git:legacy-test".into()],
    )
    .unwrap();
    assert_eq!(card.account.display_name, format!("worker_{}", rows - 1));
    assert!(store
        .resolve(&format!("WORKER_{}", rows - 1))
        .unwrap()
        .is_some());
    assert!(store
        .lookup_lease_by_thread("absent-thread")
        .unwrap()
        .is_none());
    let mut reads = 0;
    let mut high = 0;
    unsafe {
        ffi::sqlite3_trace_v2(store.db.handle(), 0, None, std::ptr::null_mut());
        ffi::sqlite3_db_status(
            store.db.handle(),
            ffi::SQLITE_DBSTATUS_CACHE_MISS,
            &mut reads,
            &mut high,
            0,
        );
    }
    (*work, reads)
}
#[test]
fn help_rows_and_vm_steps_are_independent_of_unrelated_history() {
    let (small, small_reads) = measured_help(100);
    let (large, large_reads) = measured_help(10_000);
    eprintln!("help lookup: 100 rows {small:?}, {small_reads} page reads; 10000 rows {large:?}, {large_reads} page reads");
    assert_eq!(small.scans, 0, "{small:?}");
    assert_eq!(large.scans, 0, "{large:?}");
    assert_eq!(small.statements, large.statements);
    assert!(
        large.steps <= small.steps + 32,
        "100:{small:?};10000:{large:?}"
    );
    assert!(
        large_reads <= small_reads + 12,
        "100:{small_reads} pages;10000:{large_reads} pages"
    );
}
#[test]
fn readonly_help_does_not_create_store_or_wait_on_writer_lock() {
    let empty = tempfile::tempdir().unwrap();
    assert!(read_only_help_card(empty.path(), Some("run"), None, None).is_none());
    assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
    let tmp = tempfile::tempdir().unwrap();
    let writer = PersonaStore::open(tmp.path(), true).unwrap();
    writer
        .create_persona("ag_111111111111", "test_agent", "operator")
        .unwrap();
    // This same thread holds the writer's exclusive file lock. A shared flock here deadlocks.
    let reader = PersonaStore::open_readonly(tmp.path()).unwrap().unwrap();
    assert!(read_help_card(&reader, None, Some("ag_111111111111"), None).is_some());
}

#[test]
fn retained_project_identity_preserves_legacy_notes_and_store_isolation() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let scope = crate::project::Project::resolve(&project).unwrap().scope;
    let selected = tmp.path().join("selected");
    let tasks = selected.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::set_permissions(&tasks, std::fs::Permissions::from_mode(0o700)).unwrap();
    let path = tasks.join(format!("{scope}.sqlite"));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE todo_sync_meta(singleton INTEGER PRIMARY KEY,project_id TEXT);
        INSERT INTO todo_sync_meta VALUES(1,'git:legacy-root');",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let store = PersonaStore::open(&selected, true).unwrap();
    store
        .create_persona("ag_111111111111", "test_agent", "operator")
        .unwrap();
    store
        .record_self_note(
            "git:legacy-root",
            "ag_111111111111",
            "Retained legacy project note",
            "operator",
        )
        .unwrap();
    let resolved = super::super::resolve_project_id_in_store_readonly(&project, &selected).unwrap();
    assert_eq!(resolved, "git:legacy-root");
    let card = read_help_card(&store, None, Some("ag_111111111111"), Some(&resolved)).unwrap();
    assert_eq!(card.project_notes[0].body, "Retained legacy project note");
    let other = tmp.path().join("absent");
    assert_ne!(
        super::super::resolve_project_id_in_store_readonly(&project, &other).unwrap(),
        resolved
    );
    assert!(!other.exists());
}

#[test]
fn notes_survive_first_todo_creation_with_only_two_scoped_index_probes() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let cwd = tmp.path().join("project");
    std::fs::create_dir_all(cwd.join(".git")).unwrap();
    let store_dir = tmp.path().join("store");
    let store = PersonaStore::open(&store_dir, true).unwrap();
    let persona = "ag_111111111111";
    store
        .create_persona(persona, "test_agent", "operator")
        .unwrap();
    let before = super::super::resolve_project_note_ids_readonly(&cwd, &store_dir);
    assert_eq!(before.len(), 1);
    store
        .record_self_note(
            &before[0],
            persona,
            "before Todo initialization",
            "operator",
        )
        .unwrap();
    let tasks = store_dir.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    std::fs::set_permissions(&tasks, std::fs::Permissions::from_mode(0o700)).unwrap();
    let scope = crate::project::Project::resolve(&cwd).unwrap().scope;
    let path = tasks.join(format!("{scope}.sqlite"));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE todo_sync_meta(singleton INTEGER PRIMARY KEY,project_id TEXT);
        INSERT INTO todo_sync_meta VALUES(1,'git:legacy-root');",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let after = super::super::resolve_project_note_ids_readonly(&cwd, &store_dir);
    assert_eq!(after, vec![before[0].clone(), "git:legacy-root".into()]);
    store
        .record_self_note(&after[1], persona, "legacy note", "operator")
        .unwrap();
    store
        .record_self_note(&after[0], persona, "after Todo initialization", "operator")
        .unwrap();
    store
        .record_self_note("other-project", persona, "DO NOT LEAK", "operator")
        .unwrap();
    let card = read_help_card_with_note_ids(&store, None, Some(persona), &after).unwrap();
    let bodies: Vec<_> = card.project_notes.iter().map(|n| n.body.as_str()).collect();
    assert_eq!(
        bodies,
        vec![
            "after Todo initialization",
            "legacy note",
            "before Todo initialization"
        ]
    );
    let mut excess = after.clone();
    excess.push("other-project".into());
    assert_eq!(
        store.read_project_notes_for_ids(persona, &excess).unwrap(),
        card.project_notes
    );
    let from_context =
        super::super::read_only_help_card_for_project(&store_dir, None, Some(persona), Some(&cwd))
            .unwrap();
    assert_eq!(from_context.project_notes, card.project_notes);
    let briefing = super::super::briefing::workflow_briefing_for_assignee(
        Some(&store_dir),
        &cwd,
        Some(persona),
    )
    .unwrap();
    assert!(briefing.contains("after Todo initialization"));
    assert!(!briefing.contains("DO NOT LEAK"));
    let direct = read_help_card(&store, None, Some(persona), Some(&before[0])).unwrap();
    assert_eq!(direct.project_notes.len(), 2);
}
