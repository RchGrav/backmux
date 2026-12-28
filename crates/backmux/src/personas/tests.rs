//! End-to-end integration tests for `#133` (+ Comment 551 project-scoped diary isolation
//! + Comment 579 coin transfers, consolidation, & anti-Sybil invariants).
use super::perks::{
    award_verified_coins, claim_or_reincarnate_on_launch, consolidate_persona,
    propose_independent_project, purchase_custom_color, purchase_custom_name, transfer_coins,
};
use super::store::{read_only_help_card, PersonaStore};
use super::{AwardKind, PersonaStatus};
use tempfile::TempDir;

#[test]
fn mandatory_cross_project_diary_isolation_and_global_balance_and_accomplishments() {
    let tmp = TempDir::new().unwrap();
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let p = store
        .create_persona("ag_111111111111", "regal_fleet", "account:501")
        .unwrap();

    // Persona P earns 20 coins + Supervisor accomplishment A1 in Project A
    let (p_after, _) = award_verified_coins(
        &store,
        &p.persona_id,
        20,
        AwardKind::TicketCompletion,
        "git:proj_a",
        "ProjectA",
        Some(10),
        "Eliminated redundant terminal rendering.",
        "ag_999999999999",
        Some("ag_999999999999"),
        false,
        false,
    )
    .unwrap();
    assert_eq!(p_after.coin_balance, 20);
    assert_eq!(p_after.lifetime_earned_coins, 20);
    assert_eq!(p_after.status, PersonaStatus::Eligible);

    // Record diary note D_A in Project A
    store
        .record_self_note(
            "git:proj_a",
            &p.persona_id,
            "ProjectA internal: watch damage propagation in comp_blit.",
            &p.persona_id,
        )
        .unwrap();
    drop(store);

    // Reincarnate (-10 coins) into Project B
    let (reinc, did_reinc) = claim_or_reincarnate_on_launch(
        tmp.path(),
        "aabbccddeeff",
        "node_a",
        None,
        None,
        None,
        Some(0),
    )
    .unwrap();
    assert!(did_reinc);
    assert_eq!(reinc.persona_id, "ag_111111111111");
    assert_eq!(reinc.coin_balance, 10);
    assert_eq!(reinc.lifetime_earned_coins, 20);

    // Inspect read_only_help_card in Project B -> MUST show balance=10, earned=20, A1, ZERO notes from Project A!
    let card_b = read_only_help_card(
        tmp.path(),
        Some("aabbccddeeff"),
        Some(&p.persona_id),
        Some("git:proj_b"),
    )
    .unwrap();
    assert_eq!(card_b.account.coin_balance, 10);
    assert_eq!(card_b.account.lifetime_earned_coins, 20);
    assert_eq!(card_b.accomplishments.len(), 1);
    assert_eq!(
        card_b.accomplishments[0].summary,
        "Eliminated redundant terminal rendering."
    );
    assert!(
        card_b.project_notes.is_empty(),
        "Project A diary note leaked into Project B!"
    );

    // Outside any project -> ZERO diary notes!
    let card_none = read_only_help_card(tmp.path(), Some("aabbccddeeff"), Some(&p.persona_id), None)
        .unwrap();
    assert!(card_none.project_notes.is_empty());

    // Returning to Project A -> D_A IS displayed!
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
fn anti_sybil_codex_thread_lock_heat_carry_and_persona_consolidation() {
    let tmp = TempDir::new().unwrap();
    // Invariant A: Two active run_ids attached to the same CODEX_THREAD_ID resolve to one persona!
    let (p1, _) = claim_or_reincarnate_on_launch(
        tmp.path(),
        "111111111111",
        "node_a",
        Some("rigid_switch"),
        Some("codex-thread-uuid-1"),
        None,
        Some(1),
    )
    .unwrap();
    let (p2, reinc2) = claim_or_reincarnate_on_launch(
        tmp.path(),
        "222222222222",
        "node_a",
        Some("regal_fleet"),
        Some("codex-thread-uuid-1"),
        None,
        Some(2),
    )
    .unwrap();
    assert!(!reinc2);
    assert_eq!(
        p1.persona_id, p2.persona_id,
        "Shared CODEX_THREAD_ID must resolve to one active persona lease"
    );

    // Create distinct second persona and test Addendum 2 proportional heat carry on transfer
    let store = PersonaStore::open(tmp.path(), true).unwrap();
    let a = store
        .create_persona("ag_aaaaaaaaaaaa", "veteran_a", "account:501")
        .unwrap();
    let b = store
        .create_persona("ag_bbbbbbbbbbbb", "idle_b", "account:501")
        .unwrap();
    award_verified_coins(
        &store,
        &a.persona_id,
        20,
        AwardKind::TicketCompletion,
        "git:p1",
        "Backmux",
        Some(1),
        "Fixed peer mesh framing.",
        "account:501",
        None,
        true,
        false,
    )
    .unwrap();
    // Give veteran_a H=30 directly to test exact Addendum 2 formula
    store
        .db
        .execute(
            "UPDATE personas SET recency_heat=30 WHERE persona_id=?1",
            [&a.persona_id],
        )
        .unwrap();

    // Transfer 10 coins from (balance=20, H=30) to (balance=0, H=0) => delta_H = ceil(30*10/20) = 15
    let (a_after, b_after, delta_h) = transfer_coins(
        &store,
        &a.persona_id,
        &b.persona_id,
        10,
        Some("Thanks for the audit"),
        &a.persona_id,
    )
    .unwrap();
    assert_eq!(delta_h, 15);
    assert_eq!(a_after.coin_balance, 10);
    assert_eq!(a_after.recency_heat, 30, "Sender heat must NOT drop on transfer");
    assert_eq!(a_after.gifted_coins_sent, 10);
    assert_eq!(b_after.coin_balance, 10);
    assert_eq!(b_after.lifetime_earned_coins, 0, "Gifted coins never inflate earned rank");
    assert_eq!(b_after.gifted_coins_received, 10);
    assert_eq!(b_after.recency_heat, 15);
    assert_eq!(b_after.status, PersonaStatus::Eligible);

    // Consolidate veteran_a into idle_b
    let (from_cons, into_cons) =
        consolidate_persona(&store, &a.persona_id, &b.persona_id, "account:501").unwrap();
    assert_eq!(from_cons.coin_balance, 0);
    assert_eq!(
        from_cons.status,
        PersonaStatus::ConsolidatedInto(b.persona_id.clone())
    );
    assert_eq!(into_cons.coin_balance, 20);
    assert_eq!(into_cons.recency_heat, 30, "Merged heat must be max(H_to, H_from)");
    let accs = store.accomplishments_for(&b.persona_id, 10).unwrap();
    assert_eq!(accs.len(), 1);
    assert_eq!(accs[0].earned_by_persona_id, a.persona_id);

    // Leaderboard default excludes consolidated, --all preserves provenance
    let default_lb = store.leaderboard(false, false, false, 20).unwrap();
    assert!(!default_lb.iter().any(|p| p.persona_id == a.persona_id));
    let all_lb = store.leaderboard(true, false, false, 20).unwrap();
    assert!(all_lb.iter().any(|p| p.persona_id == a.persona_id));
}

#[test]
fn anti_rationalization_guardrails_perks_and_read_only_help_invariant() {
    // Read-only help on fresh empty dir MUST NOT create personas/ dir or ledger.sqlite!
    let fresh = TempDir::new().unwrap();
    assert!(read_only_help_card(fresh.path(), Some("abcdef123456"), None, None).is_none());
    assert!(
        !fresh.path().join("personas").exists(),
        "read_only_help_card must never create files or directories"
    );

    let store = PersonaStore::open(fresh.path(), true).unwrap();
    let p = store
        .create_persona("ag_555555555555", "honest_scout", "account:501")
        .unwrap();

    // Self-award by non-human rejected
    assert!(award_verified_coins(
        &store,
        &p.persona_id,
        20,
        AwardKind::TicketCompletion,
        "git:p1",
        "Backmux",
        Some(5),
        "Claimed all 80 letters.",
        &p.persona_id,
        Some(&p.persona_id),
        false,
        false
    )
    .is_err());

    // Empty accomplishment rejected
    assert!(award_verified_coins(
        &store,
        &p.persona_id,
        20,
        AwardKind::InvestigationOrIntegrity,
        "git:p1",
        "Backmux",
        None,
        "   ",
        "account:501",
        None,
        true,
        false
    )
    .is_err());

    // Award 100 coins via Integrity commendation
    let (p, _) = award_verified_coins(
        &store,
        &p.persona_id,
        100,
        AwardKind::InvestigationOrIntegrity,
        "git:p1",
        "Backmux",
        Some(9),
        "Caught silent FFI UB before release.",
        "account:501",
        None,
        true,
        false,
    )
    .unwrap();
    assert_eq!(p.supervisor_commendations, 1);

    // Purchase custom name (15c), custom color (10c), and independent project (50c)
    let p = purchase_custom_name(&store, fresh.path(), &p.persona_id, "cobalt_fox", &p.persona_id)
        .unwrap();
    assert_eq!(p.display_name, "cobalt_fox");
    assert_eq!(p.coin_balance, 85);
    assert_eq!(p.lifetime_earned_coins, 100);

    let p = purchase_custom_color(&store, fresh.path(), &p.persona_id, "cyan", &p.persona_id)
        .unwrap();
    assert_eq!(p.custom_color, Some(51));
    assert_eq!(p.coin_balance, 75);
    assert!(fresh.path().join("personas").join("colors.tsv").is_file());

    let (p, dir, manifest) = propose_independent_project(
        &store,
        fresh.path(),
        &p.persona_id,
        "pinot-v2-probe",
        "Investigate Pinot beat compression",
        false,
        Some("Read-only research"),
        &p.persona_id,
    )
    .unwrap();
    assert_eq!(p.coin_balance, 25);
    assert_eq!(p.lifetime_earned_coins, 100);
    assert!(dir.join("MANIFEST.json").is_file());
    assert_eq!(manifest["allow_git_push"], false);
    assert_eq!(manifest["allow_vault_secrets"], false);
}
