use crate::personas::store::PersonaStore;
use rusqlite::params;
use serde_json::{json, Value};
use tempfile::TempDir;

fn fixture() -> (TempDir, PersonaStore) {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    for id in ["builder", "reviewer", "supervisor", "other"] {
        store.create_persona(id, id, "operator").unwrap();
    }
    store
        .db
        .execute(
            "UPDATE personas SET role_tier='supervisor' WHERE persona_id='supervisor'",
            [],
        )
        .unwrap();
    for persona in ["builder", "reviewer", "supervisor"] {
        for epoch in 0..2 {
            store
                .db
                .execute(
                    "INSERT INTO persona_sessions VALUES(?1,?2,1,NULL,1)",
                    params![format!("{persona}:{epoch}"), persona],
                )
                .unwrap();
        }
    }
    (tmp, store)
}
fn review(uid: &str, epoch: i64, score: i64, revision: &str, ts: i64) -> Value {
    json!({"review_uid":uid,"target_root_id":"builder","origin_ticket_id":"store:7","attempt_epoch":epoch,"score":score,"submission_rev":revision,"note":"Verified isolated accounting and regression coverage","ts_ms":ts,"origin_store_id":"store","origin_seq":ts,"project_id":"project","reviewer_id":"reviewer","supervisor_id":"supervisor","target_session_uid":format!("builder:{epoch}"),"reviewer_session_uid":format!("reviewer:{epoch}"),"reviewer_completion_uid":format!("review-completed:{uid}"),"supervisor_session_uid":format!("supervisor:{epoch}")})
}
fn apply(store: &PersonaStore, p: &Value) {
    store.transaction(|| store.apply_review_payload(p)).unwrap();
}
fn complete(store: &PersonaStore, p: &Value, uid: &str, ts: i64) {
    let mut p = p.clone();
    p["completion_uid"] = json!(uid);
    p["completed_ms"] = json!(ts);
    store
        .transaction(|| store.apply_completion_payload(&p))
        .unwrap();
}

#[test]
fn reopened_acceptance_does_not_mint_coins_tickets_or_returns() {
    let (_tmp, store) = fixture();
    let first = review("first", 0, 4, "sha0", 100);
    let reopened = review("reopened", 1, 4, "sha1", 200);
    apply(&store, &first);
    complete(&store, &first, "done:0", 110);
    apply(&store, &reopened);
    complete(&store, &reopened, "done:1", 210);
    let p = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!(
        (p.total_coins, p.evaluated_tickets, p.completed_tickets),
        (10, 1, 1)
    );
    assert_eq!(p.mark_counts, [0, 0, 0, 0, 1, 0]);
    for id in ["builder", "reviewer", "supervisor"] {
        assert_eq!(
            store.get_by_id(id).unwrap().unwrap().reincarnations,
            1,
            "{id} farmed a returned session"
        );
    }
    let receipt = store.review_receipt(&reopened).unwrap();
    assert_eq!(receipt["accepted_review"], true);
    assert_eq!(receipt["canonical"], false);
    assert_eq!(receipt["canonical_coins"], 0);
    assert_eq!(receipt["delta_coins"], 0);
    // Repeated Done with the original passing review is also one delivery qualification.
    let mut repeated = first.clone();
    repeated["supervisor_session_uid"] = json!("supervisor:1");
    complete(&store, &repeated, "done:again", 300);
    store.reconcile_honor_session("supervisor:1").unwrap();
    assert_eq!(
        store
            .get_by_id("supervisor")
            .unwrap()
            .unwrap()
            .reincarnations,
        1
    );
}

#[test]
fn repaired_revision_can_pass_without_repaying_the_ticket() {
    let (_tmp, store) = fixture();
    let first = review("first", 0, 4, "bad", 100);
    apply(&store, &first);
    complete(&store, &first, "done", 110);
    let mut failed = review("regression", 0, 2, "bad", 120);
    failed["invalidates_review_uid"] = json!("first");
    failed["invalidation_authority"] = json!("operator");
    apply(&store, &failed);
    assert!(!store.honor_review_accepted("first").unwrap());
    let repaired = review("repair", 0, 5, "fixed", 130);
    apply(&store, &repaired);
    assert!(store.honor_review_accepted("repair").unwrap());
    assert_eq!(
        store
            .get_by_id("builder")
            .unwrap()
            .unwrap()
            .last_review_score,
        Some(5)
    );
    complete(&store, &repaired, "done:fixed", 140);
    let p = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!(
        (p.total_coins, p.evaluated_tickets, p.completed_tickets),
        (8, 1, 1)
    );
    let mut reopened_failure = review("new-failure", 1, 1, "new-bad", 200);
    reopened_failure["origin_ticket_id"] = json!("store:7");
    apply(&store, &reopened_failure);
    let p = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!((p.total_coins, p.evaluated_tickets), (4, 1));
}

#[test]
fn reopened_credit_is_order_independent_and_consolidation_is_ticket_wide() {
    for reverse in [false, true] {
        let (_tmp, store) = fixture();
        let a = review("old", 0, 4, "old", 100);
        let b = review("new", 1, 5, "new", 200);
        for p in if reverse { [&b, &a] } else { [&a, &b] } {
            apply(&store, p);
        }
        let p = store.get_by_id("builder").unwrap().unwrap();
        assert_eq!(
            (p.total_coins, p.evaluated_tickets, p.reincarnations),
            (10, 1, 1)
        );
        assert!(store.honor_review_accepted("new").unwrap());
        assert_eq!(
            store
                .get_by_id("builder")
                .unwrap()
                .unwrap()
                .last_review_score,
            Some(5)
        );
    }
    let (_tmp, store) = fixture();
    apply(&store, &review("a", 0, 4, "a", 100));
    let mut other = review("b", 1, 5, "b", 200);
    other["target_root_id"] = json!("other");
    other["target_session_uid"] = Value::Null;
    apply(&store, &other);
    store.transaction(|| {store.db.execute("UPDATE personas SET consolidated_into='other',status='consolidated' WHERE persona_id='builder'",[]).map_err(|e|e.to_string())?;store.replay_consolidated_roots("builder","other")}).unwrap();
    let p = store.get_by_id("other").unwrap().unwrap();
    assert_eq!((p.total_coins, p.evaluated_tickets), (10, 1));
    assert!(store.honor_review_accepted("b").unwrap());
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_honor_credit_corrections WHERE review_uid='b'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}

fn seed_epoch_ledger(store: &PersonaStore, p: &Value) {
    store.db.execute_batch("DELETE FROM persona_honor_migrations WHERE migration='ticket-wide-credit-v1';DROP INDEX honor_positive_once;CREATE UNIQUE INDEX honor_positive_once ON persona_reviews(origin_ticket_id,target_root_id,attempt_epoch) WHERE score>=3;").unwrap();
    store.db.execute("INSERT INTO persona_review_candidates VALUES(?1,'store:7','builder',1,?2,4,?3,200,'store',200,'reviewer','supervisor','project',?4)",params![p["review_uid"].as_str(),p["submission_rev"].as_str(),p["note"].as_str(),p.to_string()]).unwrap();
    store.db.execute("INSERT INTO persona_reviews SELECT * FROM persona_review_candidates WHERE review_uid=?1",[p["review_uid"].as_str()]).unwrap();
    for id in ["builder", "supervisor"] {
        store.db.execute("INSERT INTO persona_honor_ticket_stats SELECT persona_id,origin_ticket_id,1,coins,reviewed,first_pass,c0,c1,c2,c3,c4,c5 FROM persona_honor_ticket_stats WHERE persona_id=?1 AND origin_ticket_id='store:7' AND attempt_epoch=0",[id]).unwrap();
        store.db.execute("UPDATE personas SET total_coins=total_coins+10,evaluated_tickets=evaluated_tickets+1,first_pass_tickets=first_pass_tickets+1,mark_count_4=mark_count_4+1 WHERE persona_id=?1",[id]).unwrap();
    }
    store
        .db
        .execute(
            "UPDATE personas SET reviews_completed=reviews_completed+1 WHERE persona_id='reviewer'",
            [],
        )
        .unwrap();
    for (id, event) in [
        ("builder", "legacy-second"),
        ("reviewer", "review-completed:legacy-second"),
        ("supervisor", "legacy-done1"),
    ] {
        store
            .db
            .execute(
                "INSERT INTO persona_verified_returns VALUES(?1,?2,?3,210)",
                params![format!("{id}:1"), id, event],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO persona_honor_session_events VALUES(?1,?2,?3,210,'legacy-second')",
                params![format!("{id}:1"), event, id],
            )
            .unwrap();
        store
            .db
            .execute(
                "UPDATE personas SET reincarnations=reincarnations+1 WHERE persona_id=?1",
                [id],
            )
            .unwrap();
    }
    let mut done = p.clone();
    done["completion_uid"] = json!("legacy-done1");
    done["completed_ms"] = json!(210);
    store.db.execute("INSERT INTO persona_honor_completion_candidates VALUES('legacy-done1','builder','store:7',1,?1)",[done.to_string()]).unwrap();
}

#[test]
fn legacy_epoch_migration_is_atomic_targeted_and_runs_once() {
    let (tmp, store) = fixture();
    let first = review("legacy-first", 0, 4, "sha0", 100);
    apply(&store, &first);
    complete(&store, &first, "legacy-done0", 110);
    let mut unrelated = review("unrelated", 0, 5, "other", 50);
    unrelated["target_root_id"] = json!("other");
    unrelated["origin_ticket_id"] = json!("store:99");
    unrelated["target_session_uid"] = Value::Null;
    unrelated["reviewer_id"] = Value::Null;
    unrelated["supervisor_id"] = Value::Null;
    apply(&store, &unrelated);
    let unchanged = store.get_by_id("other").unwrap().unwrap();
    let second = review("legacy-second", 1, 4, "sha1", 200);
    seed_epoch_ledger(&store, &second);
    drop(store);
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let p = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!(
        (
            p.total_coins,
            p.evaluated_tickets,
            p.completed_tickets,
            p.reincarnations
        ),
        (10, 1, 1, 1)
    );
    assert_eq!(store.get_by_id("other").unwrap().unwrap(), unchanged);
    assert_eq!(
        store.get_by_id("reviewer").unwrap().unwrap().reincarnations,
        1
    );
    assert_eq!(
        store
            .get_by_id("supervisor")
            .unwrap()
            .unwrap()
            .reincarnations,
        1
    );
    assert!(store.honor_review_accepted("legacy-second").unwrap());
    assert_eq!(store.review_receipt(&second).unwrap()["canonical_coins"], 0);
    assert_eq!(store.db.query_row("SELECT COUNT(*) FROM persona_honor_credit_corrections WHERE review_uid='legacy-second'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    let changes = store.db.total_changes();
    store.migrate_ticket_wide_honor().unwrap();
    assert_eq!(
        store.db.total_changes(),
        changes,
        "completed migration performed recurring writes"
    );
    drop(store);
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    assert_eq!(store.get_by_id("builder").unwrap().unwrap().total_coins, 10);
    assert_eq!(store.get_by_id("other").unwrap().unwrap(), unchanged);
    assert_eq!(store.db.query_row("SELECT COUNT(*) FROM persona_honor_migrations WHERE migration='ticket-wide-credit-v1'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}

#[test]
fn supervisor_whammy_filters_credit_and_latest_formal_score_independently() {
    let (_tmp, store) = fixture();
    apply(&store, &review("old", 0, 4, "old", 100));
    store
        .db
        .execute(
            "INSERT INTO persona_whammy_markers VALUES('supervisor',150,'store',150)",
            [],
        )
        .unwrap();
    store.reproject_supervisor("supervisor").unwrap();
    let p = store.get_by_id("supervisor").unwrap().unwrap();
    assert_eq!(
        (p.total_coins, p.evaluated_tickets, p.last_review_score),
        (0, 0, None)
    );
    apply(&store, &review("new", 1, 5, "new", 200));
    let p = store.get_by_id("supervisor").unwrap().unwrap();
    assert_eq!(
        (p.total_coins, p.evaluated_tickets, p.last_review_score),
        (0, 0, Some(5))
    );
}

#[test]
fn latest_formal_mark_migration_updates_stale_score_once() {
    let (tmp, store) = fixture();
    apply(&store, &review("credited", 0, 4, "a", 100));
    apply(&store, &review("observed", 1, 5, "b", 200));
    store.db.execute_batch("UPDATE personas SET last_review_score=4 WHERE persona_id='builder';DELETE FROM persona_honor_migrations WHERE migration='latest-formal-review-v1';").unwrap();
    drop(store);
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let p = store.get_by_id("builder").unwrap().unwrap();
    assert_eq!(
        (p.total_coins, p.evaluated_tickets, p.last_review_score),
        (10, 1, Some(5))
    );
    let changes = store.db.total_changes();
    store.migrate_latest_formal_review().unwrap();
    assert_eq!(store.db.total_changes(), changes);
}
