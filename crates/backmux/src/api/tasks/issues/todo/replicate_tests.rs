//! Unit tests for `BM-65` cursor-based idempotent `todo.sync` replication.
use super::replicate::local_store_id;
use super::replicate_apply::{apply_delta, pull_delta};
use super::*;
use crate::api::tasks::issues::todo::open;
use serde_json::json;

#[test]
fn migrates_legacy_issue_events_and_stamps_origin() {
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join("tasks");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&tasks)
        .unwrap();
    let db_path = tasks.join("legacy.sqlite");
    // Seed a legacy DB without origin_store_id / origin_seq.
    {
        let j = Journal::open(&db_path, true).unwrap();
        j.db.execute_batch(SCHEMA).unwrap();
        j.db.execute(
            "INSERT INTO issues(id,title,state,priority,revision,updated_ms) VALUES(1,'Legacy','recorded','normal',0,100)",
            [],
        )
        .unwrap();
        j.db.execute(
            "INSERT INTO issue_events(issue,time_ms,actor,action,state,revision,note) VALUES(1,100,'{}','create','recorded',0,'old')",
            [],
        )
        .unwrap();
    }
    let j = open(&db_path, false).unwrap();
    let sid = local_store_id(&j).unwrap();
    assert_eq!(sid.len(), 32);
    let (osid, oseq): (String, i64) = j
        .db
        .query_row(
            "SELECT origin_store_id, origin_seq FROM issue_events WHERE seq=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(osid, sid);
    assert_eq!(oseq, 1);

    // Subsequent local inserts auto-populate via trigger.
    let actor = json!({"id":"tester"});
    j.transaction(|| {
        j.write_ticket(true, &json!({"title":"New","note":"Body"}), &actor, true)
    })
    .unwrap();
    let (osid2, oseq2): (String, i64) = j
        .db
        .query_row(
            "SELECT origin_store_id, origin_seq FROM issue_events WHERE seq=2",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(osid2, sid);
    assert_eq!(oseq2, 2);
}

#[test]
fn idempotent_apply_and_offline_id_collision_mapping() {
    let dir = tempfile::tempdir().unwrap();
    let tasks = dir.path().join("tasks");
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&tasks)
        .unwrap();
    let a = open(&tasks.join("a.sqlite"), true).unwrap();
    let b = open(&tasks.join("b.sqlite"), true).unwrap();
    let actor = json!({"id":"tester"});

    // Both stores independently create issue #1 offline.
    a.transaction(|| a.write_ticket(true, &json!({"title":"From A","note":"alpha"}), &actor, true))
        .unwrap();
    b.transaction(|| b.write_ticket(true, &json!({"title":"From B","note":"beta"}), &actor, true))
        .unwrap();
    a.transaction(|| {
        a.write_ticket(
            false,
            &json!({"id":1,"action":"comment","note":"## Workpad\nA notes"}),
            &actor,
            true,
        )
    })
    .unwrap();

    let sid_a = local_store_id(&a).unwrap();
    let delta_a = pull_delta(&a, 0, 100, None).unwrap();
    assert_eq!(delta_a["events"].as_array().unwrap().len(), 2);

    // Apply A -> B: colliding #1 gets remapped cleanly without overwriting B's #1.
    let r1 = apply_delta(
        &b,
        &json!({
            "peer": "a",
            "peer_store_id": sid_a,
            "events": delta_a["events"],
            "cursor_seq": delta_a["next_seq"],
        }),
    )
    .unwrap();
    assert_eq!(r1["applied"], 2);
    assert_eq!(r1["skipped"], 0);

    // Re-applying same delta is strictly idempotent.
    let r2 = apply_delta(
        &b,
        &json!({
            "peer": "a",
            "peer_store_id": sid_a,
            "events": delta_a["events"],
            "cursor_seq": delta_a["next_seq"],
        }),
    )
    .unwrap();
    assert_eq!(r2["applied"], 0);
    assert_eq!(r2["skipped"], 2);

    let titles: Vec<String> = b
        .db
        .prepare("SELECT title FROM issues ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(titles, vec!["From B", "From A"]);

    let ev_count: i64 = b
        .db
        .query_row("SELECT COUNT(*) FROM issue_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ev_count, 3);
}
