//! Done must use current authenticated delivery evidence, independently of coin awards.
use super::honor_tests::{call, fixture, journal_path, ticket};
use super::*;
use crate::personas::store::PersonaStore;

fn review(host: &mut crate::api::Host, id: i64, score: u64, revision: &str) -> Value {
    let r = call(
        host,
        "todo.review",
        json!({"id":id,"review_score":score,
        "submission_rev":revision,"note":"Verified the complete delivery and its regression evidence"}),
    );
    assert_eq!(r["status"], "ok", "{r}");
    r["data"]["review"].clone()
}

fn done(host: &mut crate::api::Host, id: i64) -> Value {
    call(
        host,
        "todo.update",
        json!({"id":id,"action":"state","state":"Done"}),
    )
}

fn denied(r: &Value) {
    assert_eq!(r["error"]["code"], "passing_review_required", "{r}");
}

#[test]
fn invalidated_pass_denies_done_and_repaired_revision_pass_accepts_without_new_credit() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let pass = review(&mut host, id, 4, "revision-a");
    let failed = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":2,
        "submission_rev":"revision-a","invalidates_review_uid":pass["review_uid"],
        "note":"Confirmed regression in the accepted delivery"}),
    );
    assert_eq!(failed["status"], "ok", "{failed}");
    denied(&done(&mut host, id));
    // Repeating a positive mark on the invalidated delivery cannot erase the finding.
    review(&mut host, id, 5, "revision-a");
    denied(&done(&mut host, id));
    review(&mut host, id, 4, "revision-b");
    assert_eq!(done(&mut host, id)["status"], "ok");
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let counts: (i64,i64,i64) = p.db.query_row(
        "SELECT total_coins,evaluated_tickets,completed_tickets FROM personas WHERE persona_id='ag_123456789abc'",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(counts, (8, 1, 1));
}

#[test]
fn newer_failed_delivery_cannot_be_bypassed_by_selecting_an_old_passing_revision() {
    let (_tmp, _store, mut host) = fixture();
    let id = ticket(&mut host);
    review(&mut host, id, 4, "old-pass");
    review(&mut host, id, 2, "current-failure");
    denied(&done(&mut host, id));
    let old = call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"state",
        "state":"Done","submission_rev":"old-pass"}),
    );
    denied(&old);
    review(&mut host, id, 4, "current-repair");
    assert_eq!(done(&mut host, id)["status"], "ok");
}

#[test]
fn reopened_attempt_needs_fresh_review_but_never_mints_a_second_positive_ticket_award() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    review(&mut host, id, 4, "accepted");
    assert_eq!(done(&mut host, id)["status"], "ok");
    let reopened = call(&mut host, "todo.update", json!({"id":id,"action":"reopen"}));
    assert_eq!(reopened["status"], "ok", "{reopened}");
    denied(&done(&mut host, id));
    review(&mut host, id, 5, "reopened-delivery");
    assert_eq!(done(&mut host, id)["status"], "ok");
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let counts: (i64,i64,i64) = p.db.query_row(
        "SELECT total_coins,evaluated_tickets,completed_tickets FROM personas WHERE persona_id='ag_123456789abc'",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(counts, (10, 1, 1));
}

#[test]
fn locally_validated_inline_review_can_accept_before_outbox_reconciliation() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let j = open(&journal_path(&store), false).unwrap();
    let operator = json!({"id":"account:operator","kind":"account"});
    let args = json!({"id":id,"action":"state","state":"Done","review_score":4,
        "submission_rev":"inline","note":"Verified independent inline review"});
    j.transaction(|| j.write_ticket(false, &args, &operator, true))
        .unwrap();
    assert_eq!(j.summary(id).unwrap()["state"], "Done");
    assert!(honor_store::pending(&j).unwrap());
    honor_store::reconcile(&j).unwrap();
    assert!(!honor_store::pending(&j).unwrap());
}

#[test]
fn unsigned_or_rejected_peer_invalidation_cannot_override_authentic_evidence() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let pass = review(&mut host, id, 4, "delivery");
    let j = open(&journal_path(&store), false).unwrap();
    let operator = json!({"id":"account:operator","kind":"account"});
    let result = j
        .transaction(|| {
            j.write_ticket(
                false,
                &json!({"id":id,"action":"review",
        "review_score":2,"submission_rev":"delivery","invalidates_review_uid":pass["review_uid"],
        "note":"Confirmed escaped defect in this delivery"}),
                &operator,
                true,
            )
        })
        .unwrap();
    let authentic = result["review"].clone();
    let uid = authentic["review_uid"].as_str().unwrap();
    j.db.execute(
        "UPDATE todo_honor_outbox SET kind='remote_review' WHERE uid=?1",
        [uid],
    )
    .unwrap();
    assert_eq!(
        honor_review::require_pass(&j, id, &json!({}), true)
            .unwrap()
            .unwrap(),
        pass
    );
    honor_store::reconcile(&j).unwrap();
    assert!(
        honor_store::pending(&j).unwrap(),
        "Unsigned evidence remains pending"
    );
    j.db.execute(
        "UPDATE todo_honor_outbox SET delivered=-1 WHERE uid=?1",
        [uid],
    )
    .unwrap();
    assert_eq!(
        honor_review::require_pass(&j, id, &json!({}), true)
            .unwrap()
            .unwrap(),
        pass
    );

    // A forged copy can be quarantined without excluding the subsequently repaired,
    // authenticated invalidation from the acceptance decision.
    let mut forged = authentic.clone();
    forged["note"] = json!("Forged transport copy with changed review evidence");
    j.db.execute(
        "UPDATE todo_honor_reviews SET payload=?1 WHERE review_uid=?2",
        params![forged.to_string(), uid],
    )
    .unwrap();
    j.db.execute(
        "UPDATE todo_honor_outbox SET delivered=0,payload=?1 WHERE uid=?2",
        params![forged.to_string(), uid],
    )
    .unwrap();
    crate::personas::honor::record_todo_review(&store, &authentic).unwrap();
    honor_store::reconcile(&j).unwrap();
    assert!(!honor_store::pending(&j).unwrap());
    let quarantined: bool =
        j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM todo_honor_quarantine WHERE uid=?1)",
            [uid],
            |r| r.get(0),
        )
        .unwrap();
    assert!(quarantined);
    let error = honor_review::require_pass(&j, id, &json!({}), true).unwrap_err();
    denied(&error.body);
}

#[test]
fn a_coin_deduplicated_causal_failure_still_revokes_the_pass() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let pass = review(&mut host, id, 4, "same-buggy");
    review(&mut host, id, 2, "same-buggy");
    let failure = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":1,
        "submission_rev":"same-buggy","invalidates_review_uid":pass["review_uid"],
        "note":"Confirmed causal regression despite an earlier noncausal mark"}),
    );
    assert_eq!(failure["status"], "ok", "{failure}");
    // Replaces the incorrect assertion that losing a coin slot erased causal evidence.
    denied(&done(&mut host, id));
    review(&mut host, id, 3, "repaired");
    assert_eq!(done(&mut host, id)["status"], "ok");
    let p = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let counts:(i64,i64,i64)=p.db.query_row(
        "SELECT total_coins,evaluated_tickets,completed_tickets FROM personas WHERE persona_id='ag_123456789abc'",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(counts, (8, 1, 1));
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn changed_bound_workspace_head_needs_a_fresh_review_even_without_a_new_review_event() {
    let (tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let workspace = tmp.path().join("delivery");
    std::fs::create_dir(&workspace).unwrap();
    git(&workspace, &["init", "-q"]);
    git(
        &workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "Initial delivery",
        ],
    );
    let old_head = git(&workspace, &["rev-parse", "HEAD"]);
    {
        let j = open(&journal_path(&store), false).unwrap();
        j.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,workspace)
            VALUES(?1,0,'test','implementation','builder',1,'succeeded',0,?2)",
            params![id,workspace.to_str()]).unwrap();
    }
    review(&mut host, id, 4, &old_head);
    git(
        &workspace,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "Repaired delivery",
        ],
    );
    denied(&done(&mut host, id));
    for state in ["done", " D_o-n e "] {
        let stale = call(
            &mut host,
            "todo.update",
            json!({"id":id,"action":"state","state":state}),
        );
        denied(&stale);
    }
    let stale = call(
        &mut host,
        "todo.update",
        json!({"id":id,"action":"state","state":"Done",
        "submission_rev":old_head}),
    );
    denied(&stale);
    let new_pass = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":4,
        "note":"Verified current bound workspace delivery"}),
    );
    assert_eq!(new_pass["status"], "ok", "{new_pass}");
    assert_eq!(
        new_pass["data"]["review"]["submission_rev"],
        git(&workspace, &["rev-parse", "HEAD"])
    );
    assert_eq!(done(&mut host, id)["status"], "ok");
}

#[test]
fn creating_an_unassigned_done_item_does_not_require_an_existing_journal() {
    let (_tmp, _store, mut host) = fixture();
    let created = call(
        &mut host,
        "todo.create",
        json!({"title":"Administrative record","state":"Done"}),
    );
    assert_eq!(created["status"], "ok", "{created}");
}
