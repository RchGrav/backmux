//! Regression coverage for explicit launch choice and empirically classified sinks.
use super::*;
use crate::personas::{awards, launch_claim, perks, AwardKind};
use tempfile::TempDir;

fn funded_store(tmp: &TempDir) -> PersonaStore {
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    for (id, name) in [("ag_111111111111", "chosen"), ("ag_222222222222", "other")] {
        store.create_persona(id, name, "seed").unwrap();
        awards::award_verified_coins(
            &store,
            name,
            200,
            AwardKind::EpicSupervision,
            "project",
            "Project",
            None,
            "Verified work",
            "account:1",
            None,
            true,
            false,
        )
        .unwrap();
    }
    store
}

#[test]
fn explicit_launch_resurrection_is_atomic_and_preserves_awards() {
    let tmp = TempDir::new().unwrap();
    let store = funded_store(&tmp);
    let before = store.economy_report(None).unwrap();
    drop(store);
    let (chosen, reincarnated) = perks::claim_or_reincarnate_on_launch(
        tmp.path(),
        "1111aaaabbbb",
        "node",
        None,
        None,
        Some("chosen"),
        Some(7),
    )
    .unwrap();
    assert!(reincarnated);
    assert_eq!(chosen.display_name, "chosen");
    assert_eq!(chosen.coin_balance, 190);
    assert_eq!(chosen.lifetime_earned_coins, 200);
    let (replayed, _) = perks::claim_or_reincarnate_on_launch(
        tmp.path(),
        "1111aaaabbbb",
        "node",
        None,
        None,
        Some("chosen"),
        Some(7),
    )
    .unwrap();
    assert_eq!(replayed.coin_balance, 190);
    let store = PersonaStore::open(tmp.path(), false).unwrap();
    let after = store.economy_report(None).unwrap();
    assert_eq!(before["issuance"], after["issuance"]);
    assert_eq!(after["spending_and_sinks"]["total_coins_sunk"], 10);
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
    assert_eq!(store.resolve("other").unwrap().unwrap().coin_balance, 200);
    assert_eq!(
        store.economy_report(None).unwrap()["spending_and_sinks"]["total_coins_sunk"],
        0
    );
}

#[test]
fn economy_separates_team_creation_and_project_prices_without_double_counting() {
    let tmp = TempDir::new().unwrap();
    let store = funded_store(&tmp);
    perks::purchase_team_emblem(&store, "chosen", "test_team", Some("A"), "account:1").unwrap();
    perks::purchase_team_emblem(&store, "other", "test_team", None, "account:1").unwrap();
    perks::propose_independent_project(
        &store,
        tmp.path(),
        "chosen",
        "scratch",
        "Scratch",
        true,
        None,
        "account:1",
    )
    .unwrap();
    perks::propose_independent_project(
        &store,
        tmp.path(),
        "chosen",
        "project",
        "Project",
        false,
        None,
        "account:1",
    )
    .unwrap();
    let report = store.economy_report(None).unwrap();
    let prices = report["prices_and_earning_opportunities"]["reward_prices"]
        .as_array()
        .unwrap();
    for (name, cost) in [
        ("team_establish", 30),
        ("team_emblem", 10),
        ("scratch_creation", 25),
        ("independent_project", 50),
    ] {
        let price = prices.iter().find(|p| p["reward"] == name).unwrap();
        assert_eq!(price["purchases_observed"], 1, "{name}");
        assert_eq!(price["coins_spent"], cost, "{name}");
    }
    assert_eq!(report["spending_and_sinks"]["total_coins_sunk"], 115);
    assert_eq!(report["balances"]["circulating_supply"], 285);
    // Historical project events lacked subtype metadata: keep them unclassified,
    // rather than counting one purchase under two different prices.
    assert_eq!(
        classify_sink_kind(
            "PerkPurchaseDebit",
            Some("independent:old:Old"),
            &Value::Null
        ),
        Some("independent_or_scratch_project")
    );
}

#[test]
fn award_replay_key_cannot_silently_acknowledge_a_different_award() {
    let tmp = TempDir::new().unwrap();
    let store = funded_store(&tmp);
    let award = |coins, project| {
        awards::award_verified_coins_with_key(
            &store,
            "chosen",
            coins,
            AwardKind::EpicSupervision,
            project,
            "Project",
            Some(5),
            "Verified supervision",
            "account:1",
            None,
            true,
            false,
            Some("event-1"),
        )
    };
    let (_, receipt) = award(20, "project").unwrap();
    assert_eq!(award(20, "project").unwrap().1, receipt);
    assert!(award(30, "project")
        .unwrap_err()
        .contains("idempotency_conflict"));
    assert!(award(20, "another-project")
        .unwrap_err()
        .contains("idempotency_conflict"));
    assert_eq!(store.resolve("chosen").unwrap().unwrap().coin_balance, 220);
    assert_eq!(
        store.economy_report(None).unwrap()["issuance"]["total_award_events"],
        3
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
    assert_eq!(store.resolve("other").unwrap().unwrap().coin_balance, 200);
}

#[test]
fn empty_ledger_economy_reports_prices_and_open_bounties_without_creating_ledger() {
    let tmp = TempDir::new().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let store = tmp.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    let mut host = crate::personas::tests_economy_complete::make_human_host(&store, &project);
    let created = host
        .call(
            "todo.create",
            json!({"title": "Open task", "priority": "high"}),
            None,
        )
        .unwrap();
    assert_eq!(created.body["status"], "ok", "{}", created.body);
    let report = host.call("persona.economy", json!({}), None).unwrap();
    assert_eq!(report.body["status"], "ok", "{}", report.body);
    let prices = &report.body["data"]["prices_and_earning_opportunities"];
    assert_eq!(prices["reward_prices"].as_array().unwrap().len(), 9);
    assert_eq!(prices["current_project_open_bounties"]["open_tickets"], 1);
    assert_eq!(
        prices["current_project_open_bounties"]["available_bounty_coins"],
        20
    );
    assert!(!store.join("personas").exists());
}
