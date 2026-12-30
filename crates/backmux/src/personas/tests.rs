//! #225 replaces currency/perk assertions while retaining identity and diary isolation.
use super::{
    honor, perks,
    store::{read_only_help_card, PersonaStore},
    PersonaStatus,
};
use serde_json::json;
use tempfile::TempDir;

fn review(dir: &std::path::Path, persona: &str, ticket: i64, project: &str) {
    honor::record_todo_review(dir,&json!({"review_uid":format!("test:{ticket}"),"origin_ticket_id":format!("test:{ticket}"),"target_root_id":persona,"attempt_epoch":0,"submission_rev":"verified-revision","score":5,"note":"Eliminated redundant terminal rendering.","ts_ms":1000+ticket,"origin_store_id":"test","origin_seq":ticket,"project_id":project})).unwrap();
}
#[test]
fn mandatory_cross_project_diary_isolation_and_global_review_accomplishments() {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let p = store
        .create_persona("ag_111111111111", "regal_fleet", "account:501")
        .unwrap();
    store
        .record_self_note(
            "git:proj_a",
            &p.persona_id,
            "ProjectA internal: watch damage propagation in comp_blit.",
            &p.persona_id,
        )
        .unwrap();
    drop(store);
    review(tmp.path(), &p.persona_id, 10, "git:proj_a");
    let (returned, did_return) = perks::claim_or_reincarnate_on_launch(
        tmp.path(),
        "aabbccddeeff",
        "node_a",
        None,
        None,
        None,
        Some(0),
    )
    .unwrap();
    assert!(did_return);
    assert_eq!(returned.persona_id, p.persona_id);
    assert_eq!(returned.total_coins, 26);
    assert_eq!(returned.reincarnations, 0);
    let card_b = read_only_help_card(
        tmp.path(),
        Some("aabbccddeeff"),
        Some(&p.persona_id),
        Some("git:proj_b"),
    )
    .unwrap();
    assert_eq!(card_b.account.total_coins, 26);
    assert_eq!(card_b.account.rating(), Some(26.0));
    assert_eq!(card_b.accomplishments.len(), 1);
    assert_eq!(
        card_b.accomplishments[0].summary,
        "Eliminated redundant terminal rendering."
    );
    assert!(
        card_b.project_notes.is_empty(),
        "Project A diary leaked into Project B"
    );
    assert!(
        read_only_help_card(tmp.path(), Some("aabbccddeeff"), Some(&p.persona_id), None)
            .unwrap()
            .project_notes
            .is_empty()
    );
    let card_a = read_only_help_card(
        tmp.path(),
        Some("aabbccddeeff"),
        Some(&p.persona_id),
        Some("git:proj_a"),
    )
    .unwrap();
    assert_eq!(card_a.project_notes.len(), 1);
    assert!(card_a.project_notes[0].body.contains("damage propagation"));
}
#[test]
fn shared_thread_identity_and_canonical_consolidation_preserve_history() {
    let tmp = TempDir::new().unwrap();
    let (p1, _) = perks::claim_or_reincarnate_on_launch(
        tmp.path(),
        "111111111111",
        "node_a",
        Some("rigid_switch"),
        Some("shared-thread"),
        None,
        Some(1),
    )
    .unwrap();
    let (p2, returned) = perks::claim_or_reincarnate_on_launch(
        tmp.path(),
        "222222222222",
        "node_a",
        Some("regal_fleet"),
        Some("shared-thread"),
        None,
        Some(2),
    )
    .unwrap();
    assert!(!returned);
    assert_eq!(p1.persona_id, p2.persona_id);
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    store
        .create_persona("ag_aaaaaaaaaaaa", "veteran_a", "operator")
        .unwrap();
    store
        .create_persona("ag_bbbbbbbbbbbb", "idle_b", "operator")
        .unwrap();
    drop(store);
    review(tmp.path(), "ag_aaaaaaaaaaaa", 1, "git:p1");
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let target = store
        .honor_consolidate("ag_aaaaaaaaaaaa", "ag_bbbbbbbbbbbb", None, "operator")
        .unwrap();
    assert_eq!(target.total_coins, 26);
    assert_eq!(target.evaluated_tickets, 1);
    let old = store.get_by_id("ag_aaaaaaaaaaaa").unwrap().unwrap();
    assert_eq!(
        old.status,
        PersonaStatus::ConsolidatedInto(target.persona_id.clone())
    );
    assert_eq!(old.total_coins, 0);
    assert_eq!(
        store.resolve_root_account("veteran_a").unwrap().persona_id,
        target.persona_id
    );
    assert!(!store
        .leaderboard(false, false, false, 20)
        .unwrap()
        .iter()
        .any(|p| p.persona_id == old.persona_id));
    assert!(store
        .leaderboard(true, false, false, 20)
        .unwrap()
        .iter()
        .any(|p| p.persona_id == old.persona_id));
    let accomplishments = store.accomplishments_for(&target.persona_id, 10).unwrap();
    assert_eq!(accomplishments.len(), 1);
    assert_eq!(accomplishments[0].earned_by_persona_id, old.persona_id);
}
#[test]
fn free_identity_and_readonly_help_preserve_review_guardrails() {
    let fresh = TempDir::new().unwrap();
    assert!(read_only_help_card(fresh.path(), Some("abcdef123456"), None, None).is_none());
    assert!(!fresh.path().join("personas").exists());
    let store = PersonaStore::open(fresh.path(), true).unwrap();
    let p = store
        .create_persona("ag_555555555555", "honest_scout", "operator")
        .unwrap();
    let renamed = perks::rename_persona(
        &store,
        fresh.path(),
        &p.persona_id,
        "cobalt_fox",
        &p.persona_id,
    )
    .unwrap();
    assert_eq!(renamed.display_name, "cobalt_fox");
    assert_eq!(renamed.persona_id, p.persona_id);
    assert_eq!(renamed.total_coins, 0);
    assert!(!fresh.path().join("personas/colors.tsv").exists());
    drop(store);
    assert!(honor::validate_todo_review(
        fresh.path(),
        &json!({"persona_id":p.persona_id}),
        &p.persona_id,
        &[],
        Some(&p.persona_id),
        false,
        false
    )
    .is_err());
    let invalid = json!({"review_uid":"test:9","origin_ticket_id":"test:9","target_root_id":p.persona_id,"attempt_epoch":0,"submission_rev":"r","score":5,"note":"   ","ts_ms":9,"origin_store_id":"test","origin_seq":9});
    assert!(honor::record_todo_review(fresh.path(), &invalid).is_err());
    review(fresh.path(), &p.persona_id, 9, "git:p1");
    let store = PersonaStore::open(fresh.path(), true).unwrap();
    let p = store.get_by_id(&p.persona_id).unwrap().unwrap();
    assert_eq!(p.total_coins, 26);
    assert_eq!(p.last_review_score, Some(5));
}

#[test]
fn marker_independence_includes_consolidated_implementer_history() {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    for (id, name) in [
        ("ag_111111111111", "first_name"),
        ("ag_222222222222", "second_name"),
        ("ag_333333333333", "third_name"),
    ] {
        store.create_persona(id, name, "operator").unwrap();
    }
    store
        .honor_set_role("third_name", "reviewer", "operator")
        .unwrap();
    store
        .honor_consolidate("first_name", "third_name", Some("reviewer"), "operator")
        .unwrap();
    drop(store);
    let actor = json!({"persona_id":"ag_333333333333"});
    assert!(honor::validate_todo_review(
        tmp.path(),
        &actor,
        "second_name",
        &["first_name".into()],
        None,
        true,
        false
    )
    .is_err());
    assert!(
        honor::validate_todo_review(tmp.path(), &actor, "second_name", &[], None, true, false)
            .is_ok()
    );
    assert!(honor::validate_todo_review(
        tmp.path(),
        &actor,
        "second_name",
        &[],
        None,
        false,
        false
    )
    .is_err());
}

#[test]
fn free_rename_cannot_hide_a_historical_implementer_from_review_independence() {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let marker = store
        .create_persona("ag_111111111111", "old_name", "operator")
        .unwrap();
    store
        .create_persona("ag_222222222222", "next_name", "operator")
        .unwrap();
    store
        .honor_set_role(&marker.persona_id, "reviewer", "operator")
        .unwrap();
    perks::rename_persona(
        &store,
        tmp.path(),
        &marker.persona_id,
        "new_name",
        &marker.persona_id,
    )
    .unwrap();
    assert_eq!(
        store.resolve("old_name").unwrap().unwrap().persona_id,
        marker.persona_id
    );
    drop(store);
    let actor = json!({"persona_id":marker.persona_id});
    assert!(honor::validate_todo_review(
        tmp.path(),
        &actor,
        "next_name",
        &["old_name".into()],
        None,
        true,
        false
    )
    .is_err());
    assert!(
        honor::validate_todo_review(tmp.path(), &actor, "next_name", &[], None, true, false)
            .is_ok()
    );
}

#[test]
fn local_free_rename_keeps_newer_marker_when_old_peer_event_arrives() {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let p = store
        .create_persona("ag_111111111111", "first_name", "operator")
        .unwrap();
    perks::rename_persona(&store, tmp.path(), &p.persona_id, "new_name", "operator").unwrap();
    store.transaction(||store.apply_honor_governance(&json!({"kind":"AliasChanged","persona_id":p.persona_id,"ts_ms":1,"origin_store_id":"old-peer","origin_seq":1,"memo":"old_name"}),&json!({}))).unwrap();
    assert_eq!(
        store
            .get_by_id(&p.persona_id)
            .unwrap()
            .unwrap()
            .display_name,
        "new_name"
    );
}
