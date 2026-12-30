use super::attribution::{append_model_interval_if_changed, upsert_attempt, AttemptRecordInput};
use super::*;

fn issue(j: &Journal, title: &str) -> i64 {
    j.write_ticket(
        true,
        &json!({"title": title}),
        &json!({"id": "account:501"}),
        true,
    )
    .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap()
}

#[test]
fn model_version_and_effort_changes_preserve_closed_intervals() {
    let (_tmp, store, _, _) = super::tests_issue_186_and_tracks::mk_store_and_projects();
    let j = open(&store.join("tasks/edges.sqlite"), true).unwrap();
    let iid = issue(&j, "Model history");
    let aid = upsert_attempt(
        &j,
        None,
        &AttemptRecordInput {
            issue: iid,
            provider: Some("openai".into()),
            resolved_model: Some("configured-model".into()),
            model_version: Some("v1".into()),
            reasoning_effort: Some("low".into()),
            started_ms: Some(1000),
            ..Default::default()
        },
    )
    .unwrap();
    append_model_interval_if_changed(&j, aid, None, None, Some("v2"), None, 2000).unwrap();
    append_model_interval_if_changed(&j, aid, None, None, None, Some("high"), 3000).unwrap();
    upsert_attempt(
        &j,
        None,
        &AttemptRecordInput {
            issue: iid,
            attempt_id: Some(aid),
            provider: Some("google".into()),
            resolved_model: Some("other-model".into()),
            finished_ms: Some(4000),
            ..Default::default()
        },
    )
    .unwrap();
    let mut stmt = j.db.prepare("SELECT provider,resolved_model,model_version,reasoning_effort,ended_ms FROM todo_attempt_models WHERE attempt_id=? ORDER BY seq").unwrap();
    let rows = stmt
        .query_map([aid], |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].2.as_deref(), Some("v1"));
    assert_eq!(rows[1].2.as_deref(), Some("v2"));
    assert_eq!(rows[1].3.as_deref(), Some("low"));
    assert_eq!(rows[2].0.as_deref(), Some("openai"));
    assert_eq!(rows[2].3.as_deref(), Some("high"));
    assert_eq!(
        rows[3].2, None,
        "old model version must not leak to new model"
    );
    assert!(rows.iter().all(|r| r.4.is_some()));
}

#[test]
fn attempt_updates_cannot_cross_issues_or_reassign_unspecified_identity() {
    let (_tmp, store, _, _) = super::tests_issue_186_and_tracks::mk_store_and_projects();
    let j = open(&store.join("tasks/edges.sqlite"), true).unwrap();
    let a = issue(&j, "First issue");
    let b = issue(&j, "Second issue");
    let aid = upsert_attempt(
        &j,
        None,
        &AttemptRecordInput {
            issue: a,
            external_key: Some("external-session".into()),
            role: Some("reviewer".into()),
            persona_selector: Some("reviewer_persona".into()),
            task_family: Some("custom".into()),
            ..Default::default()
        },
    )
    .unwrap();
    for selector in [
        AttemptRecordInput {
            attempt_id: Some(aid),
            ..Default::default()
        },
        AttemptRecordInput {
            external_key: Some("external-session".into()),
            ..Default::default()
        },
    ] {
        assert!(upsert_attempt(
            &j,
            None,
            &AttemptRecordInput {
                issue: b,
                ..selector
            }
        )
        .is_err());
    }
    assert!(upsert_attempt(
        &j,
        None,
        &AttemptRecordInput {
            issue: a,
            attempt_id: Some(99999),
            ..Default::default()
        }
    )
    .is_err());
    j.db.execute("UPDATE issues SET assignee='other_worker' WHERE id=?", [a])
        .unwrap();
    upsert_attempt(
        &j,
        None,
        &AttemptRecordInput {
            issue: a,
            attempt_id: Some(aid),
            outcome: Some("review_approved".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let row: (String, String, String) =
        j.db.query_row(
            "SELECT role,persona_name,task_family FROM todo_attempts WHERE attempt_id=?",
            [aid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "reviewer".into(),
            "reviewer_persona".into(),
            "custom".into()
        )
    );
}
