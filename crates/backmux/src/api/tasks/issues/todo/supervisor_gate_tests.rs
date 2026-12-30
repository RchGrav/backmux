//! Regression tests for Supervisor Review gate enforcement and all 4 bypass closures (#129, #46.4).
use super::*;
use crate::api::tasks::issues::todo::{open, replicate_apply};
use serde_json::json;
use std::path::Path;

#[test]
fn supervisor_gate_blocks_worker_bypass_and_self_approval_and_requires_structured_escalation() {
    let j = open(Path::new("/missing-backmux-test/sup_gate"), false).unwrap();
    let sup = json!({"id":"process:s1:aaaaaaaaaaaa","process":"aaaaaaaaaaaa","persona_id":"ag_111111111111","name":"sup_lead"});
    let worker = json!({"id":"process:s1:bbbbbbbbbbbb","process":"bbbbbbbbbbbb","persona_id":"ag_222222222222","name":"worker_one"});
    let human_actor = json!({"id":"account:501","kind":"account"});

    // Create supervised parent epic
    let epic = j
        .write_ticket(
            true,
            &json!({"title":"Parent Epic","priority":"high","supervisor":"ag_111111111111"}),
            &human_actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();

    // Worker-created subtask inherits supervisor_id without a coin bounty
    let sub = j
        .write_ticket(
            true,
            &json!({"title":"Subtask","priority":"normal","parent":epic}),
            &worker,
            false,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        ticket_supervisor_id(&j, sub).unwrap().as_deref(),
        Some("ag_111111111111")
    );
    // Worker cannot override --coins on creation
    assert!(j
        .write_ticket(
            true,
            &json!({"title":"Inflated","coins":500,"parent":epic}),
            &worker,
            false
        )
        .is_err());

    // Worker can move to in-progress (normalized!) and supervisor-review
    j.write_ticket(
        false,
        &json!({"id":sub,"action":"state","state":"in-progress"}),
        &worker,
        false,
    )
    .unwrap();
    assert_eq!(j.summary(sub).unwrap()["state"], "In Progress");

    // Worker cannot bypass supervisor into Human Review, Merging, or Done
    for forbidden in ["Human Review", "Merging", "Done", "done"] {
        let err = j
            .write_ticket(
                false,
                &json!({"id":sub,"action":"state","state":forbidden}),
                &worker,
                false,
            )
            .unwrap_err();
        assert_eq!(
            err.body["error"]["code"],
            "supervised_ticket_requires_supervisor_review"
        );
    }

    // Worker -> Supervisor Review succeeds
    j.write_ticket(
        false,
        &json!({"id":sub,"action":"state","state":"supervisor_review"}),
        &worker,
        false,
    )
    .unwrap();
    assert_eq!(j.summary(sub).unwrap()["state"], "Supervisor Review");

    // Bound supervisor escalating without 4 structured fields is rejected
    let esc_err = j
        .write_ticket(
            false,
            &json!({"id":sub,"action":"state","state":"Human Review","note":"looks good"}),
            &sup,
            false,
        )
        .unwrap_err();
    assert_eq!(esc_err.body["error"]["code"], "escalation_context_required");

    // Bound supervisor escalating with all 4 structured fields succeeds
    let good_note = "Decision Question: Ship v1?\nOptions & Risks: A vs B\nSupervisor Recommendation: Ship A\nIndependently Verified Evidence: 56/56 tests pass";
    j.write_ticket(
        false,
        &json!({"id":sub,"action":"state","state":"Human Review","note":good_note}),
        &sup,
        false,
    )
    .unwrap();
    assert_eq!(j.summary(sub).unwrap()["state"], "Human Review");

    // Bound supervisor self-approval rejected if supervisor is also assignee
    let self_t = j
        .write_ticket(
            true,
            &json!({"title":"Self Ticket","supervisor":"ag_111111111111"}),
            &human_actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    j.db.execute(
        "UPDATE issues SET assignee='ag_111111111111' WHERE id=?1",
        [self_t],
    )
    .unwrap();
    let sa_err = j
        .write_ticket(
            false,
            &json!({"id":self_t,"action":"state","state":"Done"}),
            &sup,
            false,
        )
        .unwrap_err();
    assert_eq!(sa_err.body["error"]["code"], "self_approval_forbidden");

    // Human administrative override is explicit and cannot silently omit a review.
    j.write_ticket(
        false,
        &json!({"id":self_t,"action":"state","state":"Done","unscored":true}),
        &human_actor,
        true,
    )
    .unwrap();
    assert_eq!(j.summary(self_t).unwrap()["state"], "Done");
}

#[test]
fn closes_all_four_supervisor_gate_bypasses() {
    let j = open(Path::new("/missing-backmux-test/sup_bypasses"), false).unwrap();
    let sup = json!({"id":"process:s1:aaaaaaaaaaaa","process":"aaaaaaaaaaaa","persona_id":"ag_111111111111","name":"sup_lead"});
    let worker = json!({"id":"process:s1:bbbbbbbbbbbb","process":"bbbbbbbbbbbb","persona_id":"ag_222222222222","name":"worker_one"});
    let human = json!({"id":"account:501","kind":"account"});

    let epic = j
        .write_ticket(
            true,
            &json!({"title":"Epic","priority":"high","supervisor":"ag_111111111111"}),
            &human,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();

    // Bypass 1: Worker creating a subtask directly into Done / Merging / Human Review MUST fail
    // and roll back without draining the parent's bounty pool.
    for state in ["Done", "Merging", "Human Review", "Closed"] {
        let err = j
            .transaction(|| {
                j.write_ticket(
                    true,
                    &json!({"title":"Sneaky Done","parent":epic,"state":state}),
                    &worker,
                    false,
                )
            })
            .unwrap_err();
        assert_eq!(
            err.body["error"]["code"], "supervised_ticket_requires_supervisor_review",
            "create in restricted state '{state}' should be blocked"
        );
    }
    assert!(no_bounty(&j, epic));

    // Bypass 2: Worker overriding inherited supervisor_id on subtask creation MUST fail.
    for override_sup in ["ag_222222222222", "colluder_999", "none", ""] {
        let err = j
            .write_ticket(
                true,
                &json!({"title":"Hijack Sup","parent":epic,"supervisor":override_sup}),
                &worker,
                false,
            )
            .unwrap_err();
        assert_eq!(
            err.body["error"]["code"], "supervisor_override_forbidden",
            "worker supervisor override '{override_sup}' should be blocked"
        );
    }
    // Human operator MAY still explicitly override inherited supervisor_id.
    let human_override = j
        .write_ticket(
            true,
            &json!({"title":"Human Override","parent":epic,"supervisor":"ag_333333333333"}),
            &human,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        ticket_supervisor_id(&j, human_override).unwrap().as_deref(),
        Some("ag_333333333333")
    );

    // Bypass 3: Supervisor who is assignee (without any todo_runs row) reassigning away
    // MUST still be blocked from self-approving to Done or Merging!
    let t3 = j
        .write_ticket(
            true,
            &json!({"title":"Reassign Wash","supervisor":"ag_111111111111"}),
            &human,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    // Human assigns supervisor as assignee (no todo_runs row).
    j.write_ticket(
        false,
        &json!({"id":t3,"action":"assign","note":"ag_111111111111"}),
        &human,
        true,
    )
    .unwrap();
    // Supervisor tries to self-assign directly via non-human call -> rejected.
    let self_assign_err = j
        .write_ticket(
            false,
            &json!({"id":t3,"action":"assign","note":"ag_111111111111"}),
            &sup,
            false,
        )
        .unwrap_err();
    assert_eq!(
        self_assign_err.body["error"]["code"],
        "self_approval_forbidden"
    );
    // Supervisor reassigns away to worker_one, then attempts to approve to Done & Merging.
    j.write_ticket(
        false,
        &json!({"id":t3,"action":"assign","note":"ag_222222222222"}),
        &sup,
        false,
    )
    .unwrap();
    for target_st in ["Done", "Merging"] {
        let err = j
            .write_ticket(
                false,
                &json!({"id":t3,"action":"state","state":target_st}),
                &sup,
                false,
            )
            .unwrap_err();
        assert_eq!(
            err.body["error"]["code"], "self_approval_forbidden",
            "supervisor must not wash conflict via reassign before '{target_st}'"
        );
    }

    // Bypass 4: LAN replication (`pull_delta` + `apply_delta`) MUST preserve
    // supervisor_id and parent_issue, leave retired bounty fields empty, AND enforce gate!
    let child = j
        .write_ticket(
            true,
            &json!({"title":"Replicated Child","priority":"high","parent":epic}),
            &worker,
            false,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    let src_meta = ticket_meta(&j, child).unwrap();
    assert_eq!(src_meta.supervisor_id.as_deref(), Some("ag_111111111111"));
    assert!(no_bounty(&j, child));
    assert_eq!(src_meta.parent_issue, Some(epic));

    let delta = replicate_apply::pull_delta(&j, 0, 200, None).unwrap();
    let j_peer = open(Path::new("/missing-backmux-test/sup_bypasses_peer"), false).unwrap();
    replicate_apply::apply_delta(
        &j_peer,
        &json!({
            "peer": "node_src",
            "peer_store_id": delta["store_id"],
            "events": delta["events"],
            "quota": delta["quota"],
            "cursor_seq": delta["next_seq"],
        }),
    )
    .unwrap();

    let dst_meta = ticket_meta(&j_peer, child).unwrap();
    assert_eq!(dst_meta.supervisor_id.as_deref(), Some("ag_111111111111"));
    assert!(no_bounty(&j_peer, child));
    assert_eq!(dst_meta.parent_issue, Some(epic));

    // Worker on peer node CANNOT bypass the replicated supervisor gate!
    let peer_err = j_peer
        .write_ticket(
            false,
            &json!({"id":child,"action":"state","state":"Done"}),
            &worker,
            false,
        )
        .unwrap_err();
    assert_eq!(
        peer_err.body["error"]["code"],
        "supervised_ticket_requires_supervisor_review"
    );
}

fn no_bounty(j: &Journal, id: i64) -> bool {
    j.db.query_row("SELECT coin_bounty IS NULL AND bounty_pool_remaining IS NULL FROM todo_tickets WHERE issue=?1",[id],|r|r.get(0)).unwrap()
}
