//! End-to-end verification tests for Ticket `#160` (Part 3 & Part 4):
//! 3. All 7 autonomy perks (`custom_name`, `custom_color`, `personal_workspace`,
//!    `preferred_ticket_claim`, `independent_project`/`scratch_creation`, `transfer`/`gift`,
//!    `team_emblem`) preserving `lifetime_earned_coins`.
//! 4. Cross-machine `persona.sync` convergence without balance duplication or diary leakage.
use super::cli::parse_agents_cli;
use super::perks::award_verified_coins;
use super::store::PersonaStore;
use super::tests_economy_complete::{init_git_project, make_agent_host, make_human_host};
use super::AwardKind;
use serde_json::{json, Value};
use std::path::Path;
use tempfile::TempDir;

#[test]
fn all_seven_autonomy_perks_preserve_lifetime_earned_coins_and_enforce_rules() {
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path().join("store");
    let proj_dir = tmp.path().join("proj");
    init_git_project(&proj_dir, "all-7-perks-proj");
    std::fs::create_dir_all(&store_dir).unwrap();

    {
        let store = PersonaStore::open(&store_dir, true).unwrap();
        store
            .create_persona("ag_111111111111", "starter_one", "account:501")
            .unwrap();
        store
            .create_persona("ag_222222222222", "teammate_two", "account:501")
            .unwrap();
        award_verified_coins(
            &store,
            "ag_111111111111",
            200,
            AwardKind::TicketCompletion,
            "git:p",
            "Backmux",
            Some(1),
            "Delivered 200-coin milestone.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
        award_verified_coins(
            &store,
            "ag_222222222222",
            25,
            AwardKind::TicketCompletion,
            "git:p",
            "Backmux",
            Some(2),
            "Assisted milestone verification.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
        store
            .bind_active_lease("1111aaaa1111", "ag_111111111111", "local", None)
            .unwrap();
        store
            .bind_active_lease("2222bbbb2222", "ag_222222222222", "local", None)
            .unwrap();
    }

    let mut human = make_human_host(&store_dir, &proj_dir);
    let mut agent1 = make_agent_host(&store_dir, &proj_dir, "1111aaaa1111", "starter_one");
    let mut agent2 = make_agent_host(&store_dir, &proj_dir, "2222bbbb2222", "teammate_two");

    // Create an open unblocked ticket #1, a blocked ticket #2, and an already-assigned ticket #3.
    let t1 = human
        .call("todo.create", json!({"title": "Open Claimable Ticket"}), Some(false))
        .unwrap().body["data"]["issue"]["id"].as_i64().unwrap();
    let t2 = human
        .call("todo.create", json!({"title": "Blocked Ticket", "blockedBy": t1}), Some(false))
        .unwrap().body["data"]["issue"]["id"].as_i64().unwrap();
    let t3 = human
        .call("todo.create", json!({"title": "Taken Ticket"}), Some(false))
        .unwrap().body["data"]["issue"]["id"].as_i64().unwrap();
    human
        .call("todo.update", json!({"id": t3, "action": "assign", "note": "teammate_two"}), Some(false))
        .unwrap();

    // Perk 1: custom_name (15c -> 185)
    let r = parse_agents_cli(&["rename".into(), "iron_falcon".into()]).unwrap();
    let out = agent1.call(&r.method, r.params, Some(false)).unwrap();
    assert_eq!(out.body["status"], "ok");
    assert_eq!(out.body["data"]["persona"]["display_name"], "iron_falcon");
    assert_eq!(out.body["data"]["persona"]["coin_balance"], 185);

    // Perk 2: custom_color (10c -> 175)
    let r = parse_agents_cli(&["color".into(), "--self".into(), "gold".into()]).unwrap();
    let out = agent1.call(&r.method, r.params, Some(false)).unwrap();
    assert_eq!(out.body["status"], "ok");
    assert_eq!(out.body["data"]["persona"]["custom_color"], 220);
    assert_eq!(out.body["data"]["persona"]["coin_balance"], 175);

    // Perk 3: personal_workspace (20c -> 155; second call is idempotent 0c!)
    let r = parse_agents_cli(&["workspace".into(), "--self".into()]).unwrap();
    let out1 = agent1.call(&r.method, r.params.clone(), Some(false)).unwrap();
    assert_eq!(out1.body["status"], "ok");
    assert_eq!(out1.body["data"]["purchased"], true);
    assert_eq!(out1.body["data"]["persona"]["coin_balance"], 155);
    let ws_path = Path::new(out1.body["data"]["workspace_dir"].as_str().unwrap());
    assert!(ws_path.join("README.md").is_file());
    let out2 = agent1.call(&r.method, r.params, Some(false)).unwrap();
    assert_eq!(out2.body["data"]["purchased"], false);
    assert_eq!(out2.body["data"]["persona"]["coin_balance"], 155, "repeat workspace lookup must be free");

    // Perk 4: preferred_ticket_claim (15c -> 140; blocked & taken tickets rejected at 0 cost!)
    let bad_blocked = parse_agents_cli(&["claim-ticket".into(), t2.to_string()]).unwrap();
    let res_blocked = agent1.call(&bad_blocked.method, bad_blocked.params, Some(false)).unwrap();
    assert_eq!(res_blocked.body["error"]["code"], "ticket_blocked");
    let bad_taken = parse_agents_cli(&["claim-ticket".into(), t3.to_string()]).unwrap();
    let res_taken = agent1.call(&bad_taken.method, bad_taken.params, Some(false)).unwrap();
    assert_eq!(res_taken.body["error"]["code"], "already_assigned");

    let good_claim = parse_agents_cli(&["claim-ticket".into(), format!("BM-{t1}")]).unwrap();
    let out = agent1.call(&good_claim.method, good_claim.params, Some(false)).unwrap();
    assert_eq!(out.body["status"], "ok");
    assert_eq!(out.body["data"]["persona"]["coin_balance"], 140);
    assert_eq!(out.body["data"]["issue"]["assignee"], "iron_falcon");

    // Perk 5: independent_project (50c -> 90) & scratch_creation (25c -> 65)
    let r_ind = parse_agents_cli(&[
        "propose-independent".into(),
        "zero-copy-vt".into(),
        "--title".into(),
        "Zero-copy VT parser prototype".into(),
    ])
    .unwrap();
    let out = agent1.call(&r_ind.method, r_ind.params, Some(false)).unwrap();
    assert_eq!(out.body["status"], "ok");
    assert_eq!(out.body["data"]["persona"]["coin_balance"], 90);

    let r_scr = parse_agents_cli(&[
        "propose-independent".into(),
        "micro-bench".into(),
        "--title".into(),
        "Quick benchmark".into(),
        "--scratch".into(),
    ])
    .unwrap();
    let out = agent1.call(&r_scr.method, r_scr.params, Some(false)).unwrap();
    assert_eq!(out.body["status"], "ok");
    assert_eq!(out.body["data"]["persona"]["coin_balance"], 65);

    // Perk 6: transfer / gift (15c -> 50; recipient balance 25 -> 40, recipient earned stays 25!)
    let r_gift = parse_agents_cli(&[
        "gift".into(),
        "teammate_two".into(),
        "15".into(),
        "--memo".into(),
        "Great review!".into(),
    ])
    .unwrap();
    let out = agent1.call(&r_gift.method, r_gift.params, Some(false)).unwrap();
    assert_eq!(out.body["status"], "ok");
    assert_eq!(out.body["data"]["from"]["coin_balance"], 50);
    assert_eq!(out.body["data"]["to"]["coin_balance"], 40);
    assert_eq!(out.body["data"]["to"]["lifetime_earned_coins"], 25);

    // Perk 7: team_emblem (30c to establish -> 20; 10c for teammate_two to join -> 30!)
    let r_team1 = parse_agents_cli(&[
        "team".into(),
        "sentinel_corps".into(),
        "--emblem".into(),
        "🛡".into(),
    ])
    .unwrap();
    let out1 = agent1.call(&r_team1.method, r_team1.params, Some(false)).unwrap();
    assert_eq!(out1.body["status"], "ok");
    assert_eq!(out1.body["data"]["established"], true);
    assert_eq!(out1.body["data"]["persona"]["coin_balance"], 20);
    assert_eq!(out1.body["data"]["persona"]["lifetime_earned_coins"], 200);
    assert_eq!(out1.body["data"]["persona"]["team_name"], "sentinel_corps");
    assert_eq!(out1.body["data"]["persona"]["team_emblem"], "🛡");

    let r_team2 = parse_agents_cli(&["team".into(), "sentinel_corps".into()]).unwrap();
    let out2 = agent2.call(&r_team2.method, r_team2.params, Some(false)).unwrap();
    assert_eq!(out2.body["status"], "ok");
    assert_eq!(out2.body["data"]["established"], false);
    assert_eq!(out2.body["data"]["persona"]["coin_balance"], 30);
    assert_eq!(out2.body["data"]["persona"]["lifetime_earned_coins"], 25);
    assert_eq!(out2.body["data"]["persona"]["team_emblem"], "🛡");
}

#[test]
fn cross_store_persona_sync_converges_concurrent_ledgers_idempotently_without_leaking_diaries() {
    let tmp = TempDir::new().unwrap();
    let store_a = tmp.path().join("store_a");
    let store_b = tmp.path().join("store_b");
    let proj_a = tmp.path().join("proj_a");
    init_git_project(&proj_a, "sync-proj");
    std::fs::create_dir_all(&store_a).unwrap();
    std::fs::create_dir_all(&store_b).unwrap();

    // Untrusted local agent MUST be forbidden from calling persona.sync directly!
    {
        let sa = PersonaStore::open(&store_a, true).unwrap();
        sa.create_persona("ag_111111111111", "regal_fleet", "account:501")
            .unwrap();
        sa.bind_active_lease("aaaa11112222", "ag_111111111111", "node_a", None)
            .unwrap();
        award_verified_coins(
            &sa,
            "ag_111111111111",
            50,
            AwardKind::TicketCompletion,
            "git:proj_x",
            "ProjX",
            Some(1),
            "Earned 50 coins on Machine A.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
        super::perks::purchase_team_emblem(
            &sa,
            "ag_111111111111",
            "omega_squad",
            Some("◈"),
            "ag_111111111111",
        )
        .unwrap();
        sa.record_self_note(
            "git:proj_x",
            "ag_111111111111",
            "Machine A ProjX private self-note.",
            "ag_111111111111",
        )
        .unwrap();
    }
    let mut untrusted = make_agent_host(&store_a, &proj_a, "aaaa11112222", "regal_fleet");
    let denied = untrusted
        .call("persona.sync", json!({"mode": "status"}), Some(false))
        .unwrap();
    assert_eq!(denied.body["error"]["code"], "forbidden");

    // Machine B independently creates another persona and awards coins before first sync.
    {
        let sb = PersonaStore::open(&store_b, true).unwrap();
        sb.create_persona("ag_222222222222", "pi_ranger", "account:501")
            .unwrap();
        award_verified_coins(
            &sb,
            "ag_222222222222",
            25,
            AwardKind::InvestigationOrIntegrity,
            "git:proj_y",
            "ProjY",
            Some(2),
            "Earned 25 coins on Machine B.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
    }

    let call_b = |payload: Value| -> Result<Value, String> {
        let mut hb = make_human_host(&store_b, &proj_a);
        let rep = hb.call("persona.sync", payload, Some(false)).map_err(|e| e.to_string())?;
        assert_eq!(rep.body["status"], "ok", "{rep:?}");
        Ok(rep.body["data"].clone())
    };
    let s1 = super::sync::sync_with_peer(&store_a, "node_b", "both", call_b).unwrap();
    assert!(s1["pulled_applied"].as_u64().unwrap() >= 2);
    assert!(s1["pushed_applied"].as_u64().unwrap() >= 4);

    // Concurrent award on Machine B to `regal_fleet` (+15 coins) while Machine A awards (+10 coins)!
    {
        let sa = PersonaStore::open(&store_a, false).unwrap();
        award_verified_coins(
            &sa,
            "ag_111111111111",
            10,
            AwardKind::InvestigationOrIntegrity,
            "git:proj_x",
            "ProjX",
            None,
            "Concurrent +10 on Machine A.",
            "account:501",
            None,
            true,
            true,
        )
        .unwrap();
        let sb = PersonaStore::open(&store_b, false).unwrap();
        award_verified_coins(
            &sb,
            "ag_111111111111",
            15,
            AwardKind::TicketCompletion,
            "git:proj_y",
            "ProjY",
            Some(9),
            "Concurrent +15 on Machine B.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
    }

    // Converge A <-> B, then repeat to prove 100% idempotency!
    let _ = super::sync::sync_with_peer(&store_a, "node_b", "both", |payload| {
        let mut hb = make_human_host(&store_b, &proj_a);
        Ok(hb.call("persona.sync", payload, Some(false)).unwrap().body["data"].clone())
    })
    .unwrap();
    let idem = super::sync::sync_with_peer(&store_a, "node_b", "both", |payload| {
        let mut hb = make_human_host(&store_b, &proj_a);
        Ok(hb.call("persona.sync", payload, Some(false)).unwrap().body["data"].clone())
    })
    .unwrap();
    assert_eq!(idem["pulled_applied"], 0, "repeat sync must apply 0 duplicates");
    assert_eq!(idem["pushed_applied"], 0, "repeat sync must push 0 duplicates");

    // Both stores MUST agree on exact balances:
    // regal_fleet: 50 - 30 (team) + 10 (A) + 15 (B) = 45 balance, 75 lifetime earned!
    // pi_ranger: 25 balance, 25 lifetime earned!
    for sdir in [&store_a, &store_b] {
        let ro = PersonaStore::open_readonly(sdir).unwrap().unwrap();
        let rf = ro.get_by_id("ag_111111111111").unwrap().unwrap();
        assert_eq!(rf.coin_balance, 45);
        assert_eq!(rf.lifetime_earned_coins, 75);
        assert_eq!(rf.team_name.as_deref(), Some("omega_squad"));
        assert_eq!(rf.team_emblem.as_deref(), Some("◈"));
        assert_eq!(ro.accomplishments_for("ag_111111111111", 10).unwrap().len(), 3);
        assert!(ro.read_project_notes("ag_111111111111", Some("git:proj_y")).unwrap().is_empty());
        assert_eq!(ro.read_project_notes("ag_111111111111", Some("git:proj_x")).unwrap().len(), 1);

        let pr = ro.get_by_id("ag_222222222222").unwrap().unwrap();
        assert_eq!(pr.coin_balance, 25);
        assert_eq!(pr.lifetime_earned_coins, 25);
    }
}
