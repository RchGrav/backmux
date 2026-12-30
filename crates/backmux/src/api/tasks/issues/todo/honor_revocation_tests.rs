//! Causal artifact facts survive coin deduplication and every authenticated arrival order.
use super::honor_tests::{call, fixture, journal_path, ticket};
use super::*;

#[test]
fn authenticated_revocation_survives_all_three_review_arrival_orders() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let (_tmp, store, mut host) = fixture();
        let id = ticket(&mut host);
        let j = open(&journal_path(&store), false).unwrap();
        let operator = json!({"id":"account:operator","kind":"account"});
        let mut reviews: Vec<Value> = Vec::new();
        for score in [4, 2, 1] {
            let mut args = json!({"id":id,"action":"review","review_score":score,
                "submission_rev":"same-buggy","note":"Verified concrete review evidence"});
            if score == 1 {
                args["invalidates_review_uid"] = reviews[0]["review_uid"].clone();
            }
            let r = j
                .transaction(|| j.write_ticket(false, &args, &operator, true))
                .unwrap();
            reviews.push(r["review"].clone());
        }
        // Immutable journal events remain; simulate independent replica arrival in
        // the derived review/outbox tables, with signature proofs arriving later.
        j.db.execute("DELETE FROM todo_honor_reviews WHERE issue=?1", [id])
            .unwrap();
        j.db.execute("DELETE FROM todo_honor_outbox", []).unwrap();
        let mut seen = [false; 3];
        for index in order {
            honor_store::save_review(&j, id, &reviews[index], true).unwrap();
            honor_store::reconcile(&j).unwrap();
            if seen[0] && !seen[2] {
                assert!(
                    honor_review::require_pass(&j, id, &json!({}), true).is_ok(),
                    "Unsigned causal transport evidence must not revoke a pass: {order:?}"
                );
            }
            crate::personas::honor::record_todo_review(&store, &reviews[index]).unwrap();
            honor_store::reconcile(&j).unwrap();
            seen[index] = true;
            let result = honor_review::require_pass(&j, id, &json!({}), true);
            if seen[0] && !seen[2] {
                assert_eq!(result.unwrap().unwrap(), reviews[0], "{order:?}");
            } else {
                assert_eq!(
                    result.unwrap_err().body["error"]["code"],
                    "passing_review_required",
                    "{order:?}"
                );
            }
        }
        drop(j);
        let repaired = call(
            &mut host,
            "todo.review",
            json!({"id":id,"review_score":3,
            "submission_rev":"repaired","note":"Verified regression is fixed"}),
        );
        assert_eq!(repaired["status"], "ok", "{repaired}");
        let done = call(
            &mut host,
            "todo.update",
            json!({"id":id,"action":"state","state":"Done"}),
        );
        assert_eq!(done["status"], "ok", "{done}");
        let p = crate::personas::store::PersonaStore::open_readonly(&store)
            .unwrap()
            .unwrap();
        let counts:(i64,i64,i64)=p.db.query_row(
            "SELECT total_coins,evaluated_tickets,completed_tickets FROM personas WHERE persona_id='ag_123456789abc'",
            [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(counts, (8, 1, 1), "{order:?}");
    }
}

#[test]
fn legacy_supervisor_revocations_require_matching_canonical_marker_identity() {
    let (_tmp, store, mut host) = fixture();
    let id = ticket(&mut host);
    let r = call(
        &mut host,
        "todo.review",
        json!({"id":id,"review_score":4,
        "submission_rev":"current","note":"Verified independently reviewed delivery"}),
    );
    assert_eq!(r["status"], "ok", "{r}");
    let pass = &r["data"]["review"];
    {
        let p = crate::personas::store::PersonaStore::open(&store, true).unwrap();
        for (id, name) in [
            ("ag_supervisor", "supervisor"),
            ("ag_marker", "marker"),
            ("ag_alias", "prior_supervisor"),
        ] {
            p.create_persona(id, name, "operator").unwrap();
        }
        p.db.execute("UPDATE personas SET consolidated_into='ag_supervisor',status='consolidated' WHERE persona_id='ag_alias'",[]).unwrap();
    }
    let j = open(&journal_path(&store), false).unwrap();
    // Delivered legacy rows predate the ledger's stronger supervisor validation.
    // Preserve their evidence but do not let missing/mismatched marker identity
    // turn an accepted ledger pass into a denied Todo acceptance.
    for (label, marker, supervisor) in [
        ("mismatch", Some("ag_marker"), Some("ag_supervisor")),
        ("missing-marker", None, Some("ag_supervisor")),
        ("missing-supervisor", Some("ag_marker"), None),
    ] {
        let mut legacy = pass.clone();
        legacy["review_uid"] = json!(format!("legacy:{label}"));
        legacy["score"] = json!(2);
        legacy["invalidates_review_uid"] = pass["review_uid"].clone();
        legacy["invalidation_authority"] = json!("supervisor");
        legacy["reviewer_id"] = json!(marker);
        legacy["supervisor_id"] = json!(supervisor);
        honor_store::save_review(&j, id, &legacy, true).unwrap();
        j.db.execute(
            "UPDATE todo_honor_outbox SET delivered=1 WHERE uid=?1",
            [legacy["review_uid"].as_str()],
        )
        .unwrap();
        assert_eq!(
            honor_review::require_pass(&j, id, &json!({}), true)
                .unwrap()
                .unwrap(),
            *pass,
            "{label}"
        );
        let p = crate::personas::store::PersonaStore::open_readonly(&store)
            .unwrap()
            .unwrap();
        assert!(p.invalidation_authority(&legacy, 2).is_err(), "{label}");
        assert!(p
            .honor_review_accepted(pass["review_uid"].as_str().unwrap())
            .unwrap());
    }

    // A valid consolidated alias must still revoke immediately while the local
    // journal awaits ledger ingestion, even with invalid legacy candidates present.
    let mut valid = pass.clone();
    valid["review_uid"] = json!("local:valid-alias");
    valid["score"] = json!(1);
    valid["invalidates_review_uid"] = pass["review_uid"].clone();
    valid["invalidation_authority"] = json!("supervisor");
    valid["reviewer_id"] = json!("ag_alias");
    valid["supervisor_id"] = json!("ag_supervisor");
    honor_store::save_review(&j, id, &valid, false).unwrap();
    let denied = honor_review::require_pass(&j, id, &json!({}), true).unwrap_err();
    assert_eq!(denied.body["error"]["code"], "passing_review_required");
}
