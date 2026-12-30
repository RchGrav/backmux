//! Explicit launch identity safety and non-spendable honor regressions.
use crate::personas::{launch_claim, perks, store::PersonaStore};
use serde_json::json;
use tempfile::TempDir;

fn funded_store(tmp: &TempDir) -> PersonaStore {
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    for (id, name) in [("ag_111111111111", "chosen"), ("ag_222222222222", "other")] {
        store.create_persona(id, name, "seed").unwrap();
    }
    store
        .db
        .execute(
            "UPDATE personas SET total_coins=200,evaluated_tickets=10,status='eligible'",
            [],
        )
        .unwrap();
    store
}

#[test]
fn explicit_launch_and_replay_preserve_coins_and_verified_returns() {
    let tmp = TempDir::new().unwrap();
    drop(funded_store(&tmp));
    let launch = || {
        perks::claim_or_reincarnate_on_launch(
            tmp.path(),
            "1111aaaabbbb",
            "node",
            None,
            None,
            Some("chosen"),
            Some(7),
        )
    };
    let (chosen, returned) = launch().unwrap();
    assert!(returned);
    assert_eq!(chosen.display_name, "chosen");
    assert_eq!(
        (
            chosen.total_coins,
            chosen.evaluated_tickets,
            chosen.reincarnations
        ),
        (200, 10, 0)
    );
    let (replayed, returned_again) = launch().unwrap();
    assert!(!returned_again);
    assert_eq!(
        (
            replayed.total_coins,
            replayed.evaluated_tickets,
            replayed.reincarnations
        ),
        (200, 10, 0)
    );
    let store = PersonaStore::open(tmp.path(), false).unwrap();
    assert_eq!(
        store
            .db
            .query_row("SELECT COUNT(*) FROM persona_sessions", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_events WHERE amount<0",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn explicit_choice_cannot_be_silently_replaced_by_thread_persona() {
    let tmp = TempDir::new().unwrap();
    let store = funded_store(&tmp);
    store
        .bind_active_lease("1111aaaabbbb", "ag_111111111111", "node", Some("thread"))
        .unwrap();
    drop(store);
    let err = perks::claim_or_reincarnate_on_launch(
        tmp.path(),
        "2222aaaabbbb",
        "node",
        None,
        Some("thread"),
        Some("other"),
        None,
    )
    .unwrap_err();
    assert!(err.contains("one_persona_per_thread"), "{err}");
    let err = launch_claim::preclaim_persona_for_launch(
        tmp.path(),
        "node",
        None,
        Some("thread"),
        Some("other"),
        None,
        None,
        None,
    )
    .err()
    .unwrap();
    assert!(err.contains("one_persona_per_thread"), "{err}");
    let store = PersonaStore::open(tmp.path(), false).unwrap();
    assert_eq!(store.resolve("other").unwrap().unwrap().total_coins, 200);
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_events WHERE amount<0",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[test]
fn explicit_resurrection_cannot_replace_another_personas_active_run() {
    let tmp = TempDir::new().unwrap();
    let store = funded_store(&tmp);
    store
        .bind_active_lease("1111aaaabbbb", "ag_111111111111", "node", None)
        .unwrap();
    let err = store
        .resurrect_chosen_persona(
            tmp.path(),
            "other",
            "1111aaaabbbb",
            "node",
            None,
            None,
            true,
            "account:1",
        )
        .unwrap_err();
    assert!(err.contains("persona_lease_conflict"), "{err}");
    assert_eq!(
        store
            .resolve_active_run("1111aaaabbbb")
            .unwrap()
            .unwrap()
            .display_name,
        "chosen"
    );
    assert_eq!(store.resolve("other").unwrap().unwrap().total_coins, 200);
}

#[test]
fn removed_shop_economy_and_manual_mint_verbs_fail_without_creating_ledger() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let mut host = crate::personas::tests_economy_complete::make_human_host(&store, &project);
    for action in [
        "persona.economy",
        "persona.award",
        "persona.transfer",
        "persona.perk",
    ] {
        let reply = host.call(action, json!({}), None).unwrap();
        assert_eq!(
            reply.body["error"]["code"], "deprecated_action",
            "{action}: {}",
            reply.body
        );
    }
    assert!(!store.join("personas").exists());
}

#[test]
fn review_replay_uid_cannot_acknowledge_different_review_evidence() {
    let tmp = TempDir::new().unwrap();
    let store = funded_store(&tmp);
    let review = json!({"review_uid":"event-1","origin_ticket_id":"origin:5","target_root_id":"ag_111111111111",
        "attempt_epoch":0,"submission_rev":"sha1","score":4,"note":"Verified independent regression coverage",
        "ts_ms":100,"origin_store_id":"origin","origin_seq":1,"project_id":"project"});
    store
        .transaction(|| store.apply_review_payload(&review))
        .unwrap();
    store
        .transaction(|| store.apply_review_payload(&review))
        .unwrap();
    let mut changed = review.clone();
    changed["score"] = json!(5);
    assert!(store
        .transaction(|| store.apply_review_payload(&changed))
        .unwrap_err()
        .contains("immutable"));
    changed = review.clone();
    changed["project_id"] = json!("other_project");
    assert!(store
        .transaction(|| store.apply_review_payload(&changed))
        .unwrap_err()
        .contains("immutable"));
    assert_eq!(
        store
            .db
            .query_row(
                "SELECT COUNT(*) FROM persona_review_candidates WHERE review_uid='event-1'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
}
