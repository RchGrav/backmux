//! Unit & integration tests for `P1` (`#203` — persona continuity across models,
//! multi-model intervals, two personas on one model, distinct implementer vs
//! reviewer credit, replay idempotency, low-sample undetermined winner) and the
//! supervisor-chosen resurrection + macro-economy ledger addendum.
use super::tests_issue_186_and_tracks::{mk_store_and_projects, open_host_with_proc};
use super::*;
use crate::personas::store::PersonaStore;

#[test]
fn p1_persona_continuity_multi_model_intervals_replay_idempotency_and_economy() {
    let (_tmp, store, proj_a, _proj_b) = mk_store_and_projects();
    {
        let ps = PersonaStore::open(&store, true).unwrap();
        ps.create_persona("ag_aaaa11112222", "amber_sentinel", "seed")
            .unwrap();
        ps.create_persona("ag_bbbb33334444", "regal_fleet", "seed")
            .unwrap();
        ps.create_persona("ag_cccc55556666", "strict_magma", "seed")
            .unwrap();
        let pid_a = auto_replicate::derive_project_id(&proj_a);
        ps.record_self_note(
            &pid_a,
            "ag_aaaa11112222",
            "Check flock ordering first.",
            "seed",
        )
        .unwrap();
    }

    let mut host = open_host_with_proc(&store, &proj_a, true, None);
    let t1 = host
        .call(
            "todo.create",
            json!({ "title": "Fix deadlock in flock ordering" }),
            None,
        )
        .unwrap()
        .body["data"]["issue"]["id"]
        .as_i64()
        .unwrap();
    host.call(
        "todo.update",
        json!({ "id": t1, "action": "assign", "note": "amber_sentinel" }),
        None,
    )
    .unwrap();
    let t2 = host
        .call(
            "todo.create",
            json!({ "title": "Fix race condition in session pool" }),
            None,
        )
        .unwrap()
        .body["data"]["issue"]["id"]
        .as_i64()
        .unwrap();
    host.call(
        "todo.update",
        json!({ "id": t2, "action": "assign", "note": "regal_fleet" }),
        None,
    )
    .unwrap();

    // 1. `amber_sentinel` starts Ticket 1 on Google Gemini, then switches mid-task to OpenAI Codex!
    //    Model version left omitted -> must stay `null` (unknown)!
    let att1 = host
        .call(
            "todo.attribute",
            json!({
                "issue_id": t1,
                "external_key": "t1-impl",
                "persona": "amber_sentinel",
                "role": "implementer",
                "harness": "agy",
                "provider": "google",
                "resolved_model": "gemini-2.5-pro",
                "reasoning_effort": "high",
                "task_family": "concurrency",
                "complexity": "high",
                "started_ms": 1_000
            }),
            None,
        )
        .unwrap()
        .body["data"]["attempt_id"]
        .as_i64()
        .unwrap();

    host.call(
        "todo.attribute",
        json!({
            "attempt_id": att1,
            "issue_id": t1,
            "provider": "openai",
            "resolved_model": "gpt-5-codex",
            "reasoning_effort": "high",
            "finished_ms": 61_000,
            "outcome": "approved_first_pass"
        }),
        None,
    )
    .unwrap();

    // 2. Second persona `regal_fleet` ALSO uses `openai / gpt-5-codex` on Ticket 2 (two personas, one model)
    //    and `strict_magma` acts as distinct `reviewer` on Ticket 1!
    host.call(
        "todo.attribute",
        json!({
            "issue_id": t2,
            "external_key": "t2-impl",
            "persona": "regal_fleet",
            "role": "implementer",
            "harness": "codex",
            "provider": "openai",
            "resolved_model": "gpt-5-codex",
            "reasoning_effort": "high",
            "task_family": "concurrency",
            "complexity": "high",
            "started_ms": 2_000,
            "finished_ms": 42_000,
            "rework_count": 1,
            "outcome": "approved_after_rework"
        }),
        None,
    )
    .unwrap();
    host.call(
        "todo.attribute",
        json!({
            "issue_id": t1,
            "external_key": "t1-rev",
            "persona": "strict_magma",
            "role": "reviewer",
            "harness": "codex",
            "provider": "openai",
            "resolved_model": "gpt-5-codex",
            "reasoning_effort": "high",
            "task_family": "concurrency",
            "started_ms": 62_000,
            "finished_ms": 75_000,
            "review_findings": 2,
            "outcome": "review_approved"
        }),
        None,
    )
    .unwrap();

    // Formal Todo review replaces arbitrary/manual implementer and reviewer awards.
    for rev in ["submission-1", "rebased-submission-1"] {
        let reviewed = host
            .call(
                "todo.review",
                json!({"id":t1,"review_score":5,
            "submission_rev":rev,"note":"Eliminated flock self-deadlock with verified edge cases"}),
                None,
            )
            .unwrap();
        assert_eq!(reviewed.body["status"], "ok", "{}", reviewed.body);
    }
    let ledger = PersonaStore::open_readonly(&store).unwrap().unwrap();
    let coins: i64 = ledger
        .db
        .query_row(
            "SELECT total_coins FROM personas WHERE persona_id='ag_aaaa11112222'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        coins, 26,
        "Rebased submissions must never mint a second positive credit"
    );
    drop(ledger);

    // 4. Query `by: "persona"`: proves 1 persona across 2 models + reusable prior work & notes!
    let by_p = host
        .call(
            "todo.performance",
            json!({ "by": "persona", "persona": "amber_sentinel" }),
            None,
        )
        .unwrap();
    let p_entry = &by_p.body["data"]["personas"][0];
    assert_eq!(p_entry["sample_size"], 1);
    let models_used = p_entry["models_used"].as_array().unwrap();
    assert!(models_used.contains(&json!("gemini-2.5-pro")));
    assert!(models_used.contains(&json!("gpt-5-codex")));
    assert_eq!(
        p_entry["attempts"][0]["model_intervals"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(p_entry["attempts"][0]["model_version"].is_null());
    assert_eq!(p_entry["missing_observations"]["model_version"], 1);
    assert_eq!(
        p_entry["reusable_context"]["global_accomplishments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        p_entry["reusable_context"]["project_scoped_notes"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // 5. Query `by: "assignment"`: distinct implementer vs reviewer contributions & coin reasons!
    let by_a = host
        .call(
            "todo.performance",
            json!({ "by": "assignment", "issue_id": t1 }),
            None,
        )
        .unwrap();
    let a_entry = &by_a.body["data"]["assignments"][0];
    assert_eq!(
        a_entry["implementer_contributions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        a_entry["reviewer_contributions"].as_array().unwrap().len(),
        1
    );
    assert_eq!(a_entry["coin_events"].as_array().unwrap().len(), 1);

    // 6. Query `by: "model"` within `concurrency`: proves 2 personas on `gpt-5-codex` AND
    //    `winner == "undetermined"` at low sample counts (< 5)!
    let by_m = host
        .call(
            "todo.performance",
            json!({ "by": "model", "task_family": "concurrency", "role": "implementer" }),
            None,
        )
        .unwrap();
    let fam = &by_m.body["data"]["task_families"][0];
    assert_eq!(fam["winner"], "undetermined");
    assert_eq!(
        fam["models"][0]["distinct_personas"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 7. Addendum: Supervisor-chosen resurrection (with active-lease conflict guard) + lottery + macro-economy!
    let res1 = host
        .call(
            "persona.reincarnate",
            json!({ "run_id": "aa00bb11cc22", "persona_id": "amber_sentinel" }),
            None,
        )
        .unwrap();
    assert_eq!(res1.body["status"], "ok", "{}", res1.body);
    assert_eq!(res1.body["data"]["selection_mode"], "supervisor_chosen");
    assert_eq!(res1.body["data"]["reincarnated"], true);
    assert_eq!(res1.body["data"]["persona"]["total_coins"], 26);
    assert_eq!(res1.body["data"]["persona"]["reincarnations"], 0);

    let conflict = host
        .call(
            "persona.reincarnate",
            json!({ "run_id": "dd33ee44ff55", "persona_id": "amber_sentinel" }),
            None,
        )
        .unwrap();
    assert_eq!(conflict.body["status"], "error");
    assert!(conflict.body["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("persona_lease_conflict"));

    let reviewed = host
        .call(
            "todo.review",
            json!({"id":t2,"review_score":4,
        "submission_rev":"ticket-2-final","note":"Verified session pool race fix"}),
            None,
        )
        .unwrap();
    assert_eq!(reviewed.body["status"], "ok", "{}", reviewed.body);
    let lottery = host
        .call(
            "persona.reincarnate",
            json!({ "run_id": "998877665544", "seed": 42 }),
            None,
        )
        .unwrap();
    assert_eq!(lottery.body["data"]["selection_mode"], "weighted_lottery");
    assert_eq!(
        lottery.body["data"]["persona"]["display_name"],
        "regal_fleet"
    );

    let econ = host.call("persona.economy", json!({}), None).unwrap();
    assert_eq!(econ.body["error"]["code"], "deprecated_action");
}
