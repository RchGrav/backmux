use super::store::PersonaStore;
use rusqlite::params;
use serde_json::{json, Value};
use tempfile::TempDir;

fn fixture() -> (TempDir, PersonaStore) {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    for id in ["builder", "other", "reviewer", "supervisor"] {
        store.create_persona(id, id, "operator").unwrap();
    }
    store
        .db
        .execute(
            "UPDATE personas SET role_tier='supervisor' WHERE persona_id='supervisor'",
            [],
        )
        .unwrap();
    store
        .db
        .execute(
            "UPDATE personas SET role_tier='reviewer' WHERE persona_id='reviewer'",
            [],
        )
        .unwrap();
    (tmp, store)
}
fn review(uid: &str, score: u8, revision: &str, ts: i64) -> Value {
    json!({"review_uid":uid,"origin_ticket_id":"origin:7","target_root_id":"builder","attempt_epoch":0,
       "submission_rev":revision,"score":score,"note":"Verified bounded allocations and complete regression coverage",
       "ts_ms":ts,"origin_store_id":"origin","origin_seq":ts,"reviewer_id":"reviewer","supervisor_id":"supervisor","project_id":"project"})
}
fn apply(store: &PersonaStore, p: &Value) {
    store.transaction(|| store.apply_review_payload(p)).unwrap();
}

#[test]
fn rework_counts_one_ticket_and_pass_is_not_completion() {
    let (_tmp, store) = fixture();
    apply(&store, &review("r1", 1, "sha1", 100));
    apply(&store, &review("r2", 5, "sha2", 200));
    let account = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!(
        (
            account.total_coins,
            account.evaluated_tickets,
            account.completed_tickets
        ),
        (22, 1, 0)
    );
    assert_eq!(account.mark_counts, [0, 1, 0, 0, 0, 1]);
    assert_eq!(account.first_pass_tickets, 0);
    let mut completion = review("r2", 5, "sha2", 200);
    completion["completion_uid"] = json!("done1");
    completion["completed_ms"] = json!(210);
    store
        .transaction(|| store.apply_completion_payload(&completion))
        .unwrap();
    store
        .transaction(|| store.apply_completion_payload(&completion))
        .unwrap();
    assert_eq!(
        store
            .get_by_id("builder")
            .unwrap()
            .unwrap()
            .completed_tickets,
        1
    );
    let reviewer = store.get_by_id("reviewer").unwrap().unwrap();
    assert_eq!(
        (reviewer.reviews_completed, reviewer.defects_caught),
        (2, 1)
    );
}

#[test]
fn revision_farming_and_duplicate_failed_round_are_canonical() {
    let (_tmp, store) = fixture();
    apply(&store, &review("pass2", 5, "sha2", 200));
    apply(&store, &review("pass1", 4, "sha1", 100));
    apply(&store, &review("pass3", 5, "sha3", 300));
    apply(&store, &review("fail2", 0, "bad", 200));
    apply(&store, &review("fail1", 2, "bad", 100));
    let account = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!((account.total_coins, account.evaluated_tickets), (8, 1));
    assert_eq!(account.mark_counts, [0, 0, 1, 0, 1, 0]);
    assert_eq!(
        store
            .db
            .query_row("SELECT COUNT(*) FROM persona_review_candidates", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap(),
        5
    );
    assert_eq!(
        store
            .db
            .query_row("SELECT COUNT(*) FROM persona_reviews", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn immutable_review_uid_conflict_rolls_back() {
    let (_tmp, store) = fixture();
    let p = review("r1", 4, "sha1", 100);
    apply(&store, &p);
    apply(&store, &p);
    let conflict = review("r1", 5, "sha1", 100);
    assert!(store
        .transaction(|| store.apply_review_payload(&conflict))
        .unwrap_err()
        .contains("immutable"));
    assert_eq!(store.get_by_id("builder").unwrap().unwrap().total_coins, 10);
}

#[test]
fn whammy_filters_both_numerator_and_denominator_out_of_order() {
    for reverse in [false, true] {
        let (_tmp, store) = fixture();
        if !reverse {
            apply(&store, &review("old", 5, "sha1", 100));
        }
        store
            .db
            .execute(
                "INSERT INTO persona_whammy_markers VALUES('supervisor',150,'origin',150)",
                [],
            )
            .unwrap();
        store.reproject_supervisor("supervisor").unwrap();
        if reverse {
            apply(&store, &review("old", 5, "sha1", 100));
        }
        let account = store.get_by_id("supervisor").unwrap().unwrap();
        assert_eq!(
            (
                account.total_coins,
                account.evaluated_tickets,
                account.last_review_score
            ),
            (0, 0, None)
        );
        let mut fresh = review("fresh", 4, "sha2", 200);
        fresh["origin_ticket_id"] = json!("origin:8");
        apply(&store, &fresh);
        let account = store.get_by_id("supervisor").unwrap().unwrap();
        assert_eq!((account.total_coins, account.evaluated_tickets), (10, 1));
    }
}

#[test]
fn consolidation_replays_canonical_union_without_double_positive() {
    let (_tmp, store) = fixture();
    apply(&store, &review("a", 5, "sha1", 100));
    let mut other = review("b", 5, "sha2", 200);
    other["target_root_id"] = json!("other");
    apply(&store, &other);
    store
        .transaction(|| {
            store
                .db
                .execute(
                    "UPDATE personas SET consolidated_into='other' WHERE persona_id='builder'",
                    [],
                )
                .map_err(|e| e.to_string())?;
            store.replay_consolidated_roots("builder", "other")
        })
        .unwrap();
    let account = store.get_by_id("other").unwrap().unwrap();
    assert_eq!((account.total_coins, account.evaluated_tickets), (26, 1));
    assert_eq!(
        store
            .get_by_id("reviewer")
            .unwrap()
            .unwrap()
            .reviews_completed,
        1
    );
    let mut late = review("c", 5, "sha3", 300);
    late["target_root_id"] = json!("builder");
    apply(&store, &late);
    assert_eq!(store.get_by_id("other").unwrap().unwrap().total_coins, 26);
}

#[test]
fn verified_returns_require_returned_session_and_one_fresh_event() {
    let (_tmp, store) = fixture();
    for (uid, start, returned) in [("birth", 50, 0), ("return1", 200, 1), ("return2", 400, 1)] {
        store
            .db
            .execute(
                "INSERT INTO persona_sessions VALUES(?1,'builder',?2,NULL,?3)",
                params![uid, start, returned],
            )
            .unwrap();
    }
    store
        .qualify_honor_return("builder", "birth", "birth-event", 100)
        .unwrap();
    store
        .qualify_honor_return("builder", "return1", "old-event", 100)
        .unwrap();
    store
        .qualify_honor_return("builder", "return1", "new-event", 250)
        .unwrap();
    store
        .qualify_honor_return("builder", "return1", "newer-event", 260)
        .unwrap();
    store
        .qualify_honor_return("builder", "return2", "new-event", 500)
        .unwrap();
    assert_eq!(
        store.get_by_id("builder").unwrap().unwrap().reincarnations,
        1
    );
    store
        .qualify_honor_return("builder", "return2", "second-event", 500)
        .unwrap();
    assert_eq!(
        store.get_by_id("builder").unwrap().unwrap().reincarnations,
        2
    );
}

#[test]
fn completion_before_review_is_reconciled() {
    let (_tmp, store) = fixture();
    let mut p = review("pass", 4, "sha", 100);
    p["completion_uid"] = json!("done");
    p["completed_ms"] = json!(120);
    store
        .transaction(|| store.apply_completion_payload(&p))
        .unwrap();
    assert_eq!(
        store
            .get_by_id("builder")
            .unwrap()
            .unwrap()
            .completed_tickets,
        0
    );
    apply(&store, &review("pass", 4, "sha", 100));
    assert_eq!(
        store
            .get_by_id("builder")
            .unwrap()
            .unwrap()
            .completed_tickets,
        1
    );
}

#[test]
fn escaped_defects_are_causal_idempotent_and_out_of_order_safe() {
    for reverse in [false, true] {
        let (_tmp, store) = fixture();
        let pass = review("accepted", 5, "same-sha", 100);
        let mut failed = review("regression", 2, "same-sha", 200);
        failed["invalidates_review_uid"] = json!("accepted");
        failed["invalidation_authority"] = json!("supervisor");
        failed["reviewer_id"] = json!("supervisor");
        if reverse {
            apply(&store, &failed);
            apply(&store, &pass);
        } else {
            apply(&store, &pass);
            apply(&store, &failed);
        }
        apply(&store, &failed);
        assert_eq!(
            store
                .get_by_id("reviewer")
                .unwrap()
                .unwrap()
                .escaped_defects,
            1
        );
        let mut wrong = review("wrong-revision", 2, "other-sha", 300);
        wrong["invalidates_review_uid"] = json!("accepted");
        wrong["invalidation_authority"] = json!("operator");
        assert!(store
            .transaction(|| store.apply_review_payload(&wrong))
            .is_err());
        let mut earlier = review("canonical-earlier", 4, "same-sha", 50);
        earlier["reviewer_id"] = json!("other");
        apply(&store, &earlier);
        assert_eq!(
            store
                .get_by_id("reviewer")
                .unwrap()
                .unwrap()
                .escaped_defects,
            1,
            "another positive winner cannot erase an exact causal defect attribution"
        );
    }
}

#[test]
fn receipts_keep_full_credit_separate_from_incremental_change() {
    let (_tmp, store) = fixture();
    let late = review("late", 5, "sha2", 200);
    apply(&store, &late);
    let early = review("early", 4, "sha1", 100);
    apply(&store, &early);
    let receipt = store.review_receipt(&early).unwrap();
    assert_eq!(receipt["canonical_coins"], 10);
    assert_eq!(receipt["delta_coins"], -16);
    assert_eq!(receipt["superseded_review_uids"], json!(["late"]));
    apply(&store, &early);
    assert_eq!(store.review_receipt(&early).unwrap(), receipt);
    assert_eq!(store.review_receipt(&late).unwrap()["canonical"], false);
}

#[test]
fn delayed_session_evidence_qualifies_only_canonical_review() {
    let (_tmp, store) = fixture();
    let mut p = review("passing", 4, "sha1", 100);
    p["target_session_uid"] = json!("delayed-session");
    apply(&store, &p);
    assert_eq!(
        store.get_by_id("builder").unwrap().unwrap().reincarnations,
        0
    );
    store
        .db
        .execute(
            "INSERT INTO persona_sessions VALUES('delayed-session','builder',50,150,1)",
            [],
        )
        .unwrap();
    store.reconcile_honor_session("delayed-session").unwrap();
    store.reconcile_honor_session("delayed-session").unwrap();
    assert_eq!(
        store.get_by_id("builder").unwrap().unwrap().reincarnations,
        1
    );
}

#[test]
fn ticket_projection_read_work_is_independent_of_other_ticket_history() {
    use rusqlite::StatementStatus;
    let (_tmp, store) = fixture();
    apply(&store, &review("focus", 4, "focus-sha", 100));
    let mut costs = Vec::new();
    for count in [100, 10_000] {
        store
            .db
            .execute("DELETE FROM persona_reviews WHERE review_uid<>'focus'", [])
            .unwrap();
        store.db.execute("WITH RECURSIVE n(v) AS (VALUES(1) UNION ALL SELECT v+1 FROM n WHERE v<?1) INSERT INTO persona_reviews SELECT 'other-'||v,'unrelated:'||v,'builder',0,'sha',4,'other history',v,'history',v,NULL,NULL,NULL,'{}' FROM n",[count]).unwrap();
        let mut statement=store.db.prepare("SELECT score FROM persona_reviews WHERE target_root_id=?1 AND origin_ticket_id=?2 AND ?3 IS NOT NULL").unwrap();
        let marks = statement
            .query_map(params!["builder", "origin:7", 0], |r| r.get::<_, i64>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(marks, vec![4]);
        let full_scans = statement.get_status(StatementStatus::FullscanStep);
        let vm_steps = statement.get_status(StatementStatus::VmStep);
        assert_eq!(full_scans, 0);
        costs.push(vm_steps);
    }
    assert!(
        costs[1] <= costs[0] + 10,
        "100 rows: {} VM steps; 10,000 rows: {} VM steps",
        costs[0],
        costs[1]
    );
}
