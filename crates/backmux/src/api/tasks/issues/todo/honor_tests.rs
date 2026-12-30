//! Review workflow regressions: journal/ledger recovery, canonical scope and acceptance.
use super::tests_issue_186_and_tracks::{mk_store_and_projects, open_host_with_proc};
use super::*;
use crate::api::Host;
use crate::personas::store::PersonaStore;

pub(super) fn call(host: &mut Host, name: &str, args: Value) -> Value {
    host.call(name, args, None).unwrap().body
}

pub(super) fn fixture() -> (tempfile::TempDir, PathBuf, Host) {
    let (temp, store, root, _) = mk_store_and_projects();
    let personas = PersonaStore::open(&store, true).unwrap();
    personas
        .create_persona("ag_123456789abc", "builder", "operator")
        .unwrap();
    personas
        .create_persona("ag_abcdef123456", "replacement", "operator")
        .unwrap();
    drop(personas);
    let host = open_host_with_proc(&store, &root, true, None);
    (temp, store, host)
}

pub(super) fn ticket(host: &mut Host) -> i64 {
    let r = call(
        host,
        "todo.create",
        json!({"title":"Verified implementation"}),
    );
    assert_eq!(r["status"], "ok", "{r}");
    let id = r["data"]["issue"]["id"].as_i64().unwrap();
    let r = call(
        host,
        "todo.update",
        json!({"id":id,"action":"assign","note":"builder"}),
    );
    assert_eq!(r["status"], "ok", "{r}");
    id
}

#[test]
fn scores_reconcile_automatically_and_done_requires_a_passing_review() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let denied = call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"state","state":"Done"}),
    );
    assert_eq!(
        denied["error"]["code"], "passing_review_required",
        "{denied}"
    );
    for (score, rev, note) in [
        (1, "bundle-a", "Found missing failure recovery"),
        (
            5,
            "bundle-b",
            "Verified all recovery paths and benchmark requirements",
        ),
    ] {
        let r = call(
            &mut host,
            "todo.review",
            json!({"id":id,"review_score":score,"submission_rev":rev,"note":note}),
        );
        assert_eq!(r["status"], "ok", "{r}");
        assert_eq!(r["data"]["ledger_pending"], false);
    }
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let (coins,evaluated,completed):(i64,i64,i64)=p.db.query_row("SELECT total_coins,evaluated_tickets,completed_tickets FROM personas WHERE persona_id='ag_123456789abc'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!((coins, evaluated, completed), (22, 1, 0));
    drop(p);
    let done = call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"state","state":"Done"}),
    );
    assert_eq!(done["status"], "ok", "{done}");
    let again = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":5,"submission_rev":"rebased-new-sha","note":"Repeated verification must never duplicate positive credit"}),
    );
    assert_eq!(again["status"], "ok", "{again}");
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let counts:(i64,i64,i64)=p.db.query_row("SELECT total_coins,evaluated_tickets,completed_tickets FROM personas WHERE persona_id='ag_123456789abc'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(counts, (22, 1, 1));
}

#[test]
fn extreme_marks_require_concrete_notes_and_new_builder_needs_own_pass() {
    let (_tmp, _store, mut host) = fixture();
    let id = ticket(&mut host);
    let bound = call(
        &mut host,
        "todo.attribute",
        json!({"issue_id":id,"persona":"builder","role":"implementer","external_key":"prior-builder"}),
    );
    assert_eq!(bound["status"], "ok", "{bound}");
    for score in [0, 5] {
        let bad = call(
            &mut host,
            "todo.review",
            json!({"id":id,"review_score":score,"submission_rev":"a","note":"  Too  short  "}),
        );
        assert_ne!(bad["status"], "ok");
    }
    let pass = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":4,"submission_rev":"b","note":"Verified requirements"}),
    );
    assert_eq!(pass["status"], "ok", "{pass}");
    call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"assign","note":"replacement"}),
    );
    let denied = call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"state","state":"Done"}),
    );
    assert_eq!(
        denied["error"]["code"], "passing_review_required",
        "{denied}"
    );
    let admin = call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"state","state":"Done","unscored":true}),
    );
    assert_eq!(admin["status"], "ok", "{admin}");
}

#[test]
fn origin_identity_survives_colliding_offline_local_ids() {
    let a = open(Path::new("/missing-backmux-test/honor-origin-a"), false).unwrap();
    let b = open(Path::new("/missing-backmux-test/honor-origin-b"), false).unwrap();
    let actor = json!({"id":"operator","kind":"account"});
    a.write_ticket(true, &json!({"title":"origin"}), &actor, true)
        .unwrap();
    b.write_ticket(true, &json!({"title":"collision"}), &actor, true)
        .unwrap();
    let original = honor_store::origin(&a, 1).unwrap();
    let delta = replicate_apply::pull_delta(&a, 0, 200, None).unwrap();
    replicate_apply::apply_delta(&b,&json!({"peer":"a","peer_store_id":delta["store_id"],"events":delta["events"],"cursor_seq":delta["next_seq"]})).unwrap();
    let mapped: i64 =
        b.db.query_row("SELECT id FROM issues WHERE title='origin'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_ne!(mapped, 1);
    assert_eq!(honor_store::origin(&b, mapped).unwrap(), original);
}

#[test]
fn only_explicit_operator_reopen_advances_epoch_and_unscored_is_operator_only() {
    let j = open(Path::new("/missing-backmux-test/honor-epoch"), false).unwrap();
    let actor = json!({"id":"operator","kind":"account"});
    j.write_ticket(true, &json!({"title":"admin"}), &actor, true)
        .unwrap();
    let done = json!({"id":1,"action":"state","state":"Done","unscored":true});
    assert!(j
        .transaction(|| j.write_ticket(false, &done, &actor, false))
        .is_err());
    j.transaction(|| j.write_ticket(false, &done, &actor, true))
        .unwrap();
    let reopen = json!({"id":1,"action":"reopen"});
    assert!(j
        .transaction(|| j.write_ticket(false, &reopen, &actor, false))
        .is_err());
    j.transaction(|| j.write_ticket(false, &reopen, &actor, true))
        .unwrap();
    assert_eq!(honor_store::epoch(&j, 1).unwrap(), 1);
    assert!(j
        .transaction(|| j.write_ticket(false, &reopen, &actor, true))
        .is_err());
}

pub(super) fn journal_path(store: &Path) -> PathBuf {
    std::fs::read_dir(store.join("tasks"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "sqlite"))
        .unwrap()
}

#[test]
fn journal_first_review_recovers_after_missing_ledger_ack_without_double_credit() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let path = journal_path(&store);
    let actor = json!({"id":"account:operator","kind":"account"});
    {
        let j = open(&path, false).unwrap();
        j.transaction(||j.write_ticket(false,&json!({"id":id,"action":"review","review_score":4,"submission_rev":"recovery-final","note":"Verified durable reconciliation"}),&actor,true)).unwrap();
        assert!(honor_store::pending(&j).unwrap());
    }
    {
        let j = open(&path, false).unwrap();
        assert!(!honor_store::pending(&j).unwrap());
        // Simulate a committed ledger whose journal delivery acknowledgment was lost.
        j.db.execute("UPDATE todo_honor_outbox SET delivered=0", [])
            .unwrap();
    }
    let j = open(&path, false).unwrap();
    assert!(!honor_store::pending(&j).unwrap());
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let coins: i64 =
        p.db.query_row(
            "SELECT total_coins FROM personas WHERE persona_id='ag_123456789abc'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(coins, 10);
    let rows: i64 =
        j.db.query_row(
            "SELECT COUNT(*) FROM todo_attempt_coins WHERE issue=?1",
            [id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn unsigned_peer_review_remains_pending_and_cannot_mint_or_authorize_done() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let j = open(&journal_path(&store), false).unwrap();
    let payload = json!({"review_uid":"peer:7","origin_ticket_id":honor_store::origin(&j,id).unwrap(),
        "attempt_epoch":0,"target_root_id":"ag_123456789abc","submission_rev":"forged",
        "score":5,"note":"Claimed review without signed ledger evidence",
        "ts_ms":1,"origin_store_id":"peer","origin_seq":7});
    honor_store::save_review(&j, id, &payload, true).unwrap();
    honor_store::reconcile(&j).unwrap();
    assert!(honor_store::pending(&j).unwrap());
    let denied = honor_review::require_pass(&j, id, &json!({}), true).unwrap_err();
    assert_eq!(denied.body["error"]["code"], "passing_review_required");
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let coins: i64 =
        p.db.query_row(
            "SELECT total_coins FROM personas WHERE persona_id='ag_123456789abc'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(coins, 0);
}

#[test]
fn invalidation_is_causally_bound_to_reviewed_submission() {
    let (_tmp, _store, mut host) = fixture();
    let id = ticket(&mut host);
    let pass = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":4,"submission_rev":"accepted","note":"Verified initial submission"}),
    );
    assert_eq!(pass["status"], "ok", "{pass}");
    let uid = &pass["data"]["review"]["review_uid"];
    let wrong = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":2,"submission_rev":"different","note":"A different revision is unrelated","invalidates_review_uid":uid}),
    );
    assert_ne!(wrong["status"], "ok");
    let finding = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":2,"submission_rev":"accepted","note":"Confirmed regression in the accepted revision","invalidates_review_uid":uid}),
    );
    assert_eq!(finding["status"], "ok", "{finding}");
}

#[test]
fn review_assignment_and_transitive_implementer_independence_are_enforced() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    {
        let p = PersonaStore::open(&store, true).unwrap();
        p.create_persona("ag_111122223333", "auditor", "operator")
            .unwrap();
        p.create_persona("ag_999988887777", "old_auditor", "operator")
            .unwrap();
        p.db.execute(
            "UPDATE personas SET role_tier='reviewer' WHERE persona_id='ag_111122223333'",
            [],
        )
        .unwrap();
        p.db.execute("UPDATE personas SET consolidated_into='ag_111122223333' WHERE persona_id='ag_999988887777'",[]).unwrap();
    }
    let j = open(&journal_path(&store), false).unwrap();
    let operator = json!({"id":"account:operator","kind":"account"});
    let reviewer = json!({"id":"process:test:111122223333","kind":"process","process":"111122223333","persona_id":"ag_111122223333"});
    let review = json!({"id":id,"action":"review","review_score":4,"submission_rev":"reviewed","note":"Verified independent review"});
    let denied = j
        .transaction(|| j.write_ticket(false, &review, &reviewer, false))
        .unwrap_err();
    assert_eq!(denied.body["error"]["code"], "review_forbidden");
    j.transaction(|| {
        j.write_ticket(
            false,
            &json!({"id":id,"action":"review-assign","reviewer":"auditor"}),
            &operator,
            true,
        )
    })
    .unwrap();
    j.transaction(|| j.write_ticket(false, &review, &reviewer, false))
        .unwrap();
    // Historical identity remains an implementer after consolidation and reassignment.
    supervisor_gate::record_assignee_history(&j, id, "old_auditor", "operator").unwrap();
    let denied = j
        .transaction(|| j.write_ticket(false, &review, &reviewer, false))
        .unwrap_err();
    assert_eq!(denied.body["error"]["code"], "review_forbidden");
}

#[test]
fn signed_evidence_recovers_reserved_uid_and_quarantines_forged_copy() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let j = open(&journal_path(&store), false).unwrap();
    let operator = json!({"id":"account:operator","kind":"account"});
    let recorded = j
        .transaction(|| {
            j.write_ticket(
                false,
                &json!({"id":id,"action":"review","review_score":4,
        "submission_rev":"authentic","note":"Verified authentic independent review"}),
                &operator,
                true,
            )
        })
        .unwrap();
    let authentic = recorded["review"].clone();
    let uid = authentic["review_uid"].as_str().unwrap();
    let mut forged = authentic.clone();
    forged["score"] = json!(5);
    forged["note"] = json!("Forged peer evidence reserved the legitimate review identity");
    // Simulate the peer's unsigned Todo copy arriving before its signed persona event.
    j.db.execute(
        "UPDATE issue_events SET note=?1 WHERE seq=?2",
        params![forged.to_string(), recorded["event"].as_i64()],
    )
    .unwrap();
    j.db.execute(
        "UPDATE todo_honor_reviews SET score=5,payload=?1 WHERE review_uid=?2",
        params![forged.to_string(), uid],
    )
    .unwrap();
    j.db.execute(
        "UPDATE todo_honor_outbox SET kind='remote_review',payload=?1 WHERE uid=?2",
        params![forged.to_string(), uid],
    )
    .unwrap();
    crate::personas::honor::record_todo_review(&store, &authentic).unwrap();
    honor_store::reconcile(&j).unwrap();
    assert!(!honor_store::pending(&j).unwrap());
    let raw: String =
        j.db.query_row(
            "SELECT note FROM issue_events WHERE seq=?1",
            [recorded["event"].as_i64()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&raw).unwrap(),
        forged,
        "Immutable source evidence is retained"
    );
    let quarantined: String =
        j.db.query_row(
            "SELECT payload FROM todo_honor_quarantine WHERE uid=?1",
            [uid],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&quarantined).unwrap(), forged);
    let accepted = honor_review::require_pass(&j, id, &json!({}), true)
        .unwrap()
        .unwrap();
    assert_eq!(accepted, authentic);
    let mut detail = json!({});
    honor_recovery::details(&j, id, &mut detail).unwrap();
    assert_eq!(detail["reviews"][0]["ledger_status"], "verified");
    assert!(detail["reviews"][0]["quarantined_copy_reason"]
        .as_str()
        .is_some());
}
