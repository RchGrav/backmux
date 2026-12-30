//! Deterministic unit tests for `P2` (`#204` — rolling common-wall-window
//! token/min burn, dual session counters, reset epochs, missing reporters,
//! completed-run contribution, supervisor change, shared `quota_pool` `% points/hr`
//! burn, and context-occupancy separation).
use super::*;
use std::fs;
use std::os::unix::fs::DirBuilderExt;

pub(super) fn setup_journal() -> (tempfile::TempDir, PathBuf, Journal) {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    let db_path = store.join("tasks").join("scope.sqlite");
    let j = open(&db_path, true).unwrap();
    (dir, store, j)
}

#[test]
fn p2_overlapping_agents_dual_counters_reset_completed_run_coverage_and_quota_pools() {
    let (_tmp, store, j) = setup_journal();
    let actor = json!({"id": "account:501"});
    let t1 = j
        .write_ticket(
            true,
            &json!({"title": "Agent A work", "supervisor": "sup_alpha"}),
            &actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    let t2 = j
        .write_ticket(
            true,
            &json!({"title": "Agent B work", "supervisor": "sup_alpha"}),
            &actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    let t3 = j
        .write_ticket(
            true,
            &json!({"title": "Silent missing reporter", "supervisor": "sup_alpha"}),
            &actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();

    // Insert 3 runs: run 1 completes at t=45s, run 2 stays running, run 3 stays running with ZERO reports!
    j.db.execute(
        "INSERT INTO todo_runs(run,issue,revision,owner,role,agent,attempt,status,started_ms,finished_ms)
         VALUES (1,?1,0,'o','implementation','agy-worker',0,'handoff',10000,45000),
                (2,?2,0,'o','implementation','codex-worker',0,'running',10000,NULL),
                (3,?3,0,'o','implementation','silent-worker',0,'running',15000,NULL)",
        params![t1, t2, t3],
    )
    .unwrap();
    burn::seed_run_baseline(
        &j,
        1,
        t1,
        10_000,
        &burn::UsageObservation {
            persona_id: Some("ag_p1".into()),
            harness: Some("agy".into()),
            provider: Some("google".into()),
            model: Some("gemini-2.5-pro".into()),
            quota_pool: Some("google-default".into()),
            ..Default::default()
        },
    );
    burn::seed_run_baseline(
        &j,
        2,
        t2,
        10_000,
        &burn::UsageObservation {
            persona_id: Some("ag_p2".into()),
            harness: Some("codex".into()),
            provider: Some("openai".into()),
            model: Some("gpt-5-codex".into()),
            quota_pool: Some("openai-default".into()),
            ..Default::default()
        },
    );

    // 1. Overlapping agents in the same 60s window (`[10_000..=70_000]`):
    //    Run 1 (completed at 45s!) reports +6,000 total (input 4000, output 2000, cached 1500, reasoning 800 -> NO subset double-count!).
    let r1 = burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            run: Some(1),
            issue: Some(t1),
            persona_id: Some("ag_p1".into()),
            harness: Some("agy".into()),
            provider: Some("google".into()),
            model: Some("gemini-2.5-pro".into()),
            input_tokens: Some(4_000),
            output_tokens: Some(2_000),
            cached_tokens: Some(1_500),
            reasoning_tokens: Some(800),
            total_tokens: Some(6_000),
            context_used: Some(48_000),
            context_size: Some(200_000),
            ts_ms: Some(30_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(r1.delta_total, 6_000);
    // Duplicate retry/reconnect report at t=35s MUST yield delta=0!
    let r1_dup = burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            run: Some(1),
            input_tokens: Some(4_000),
            output_tokens: Some(2_000),
            cached_tokens: Some(1_500),
            reasoning_tokens: Some(800),
            total_tokens: Some(6_000),
            ts_ms: Some(35_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(r1_dup.duplicate_ignored);
    assert_eq!(r1_dup.delta_total, 0);

    // 2. Run 2 reports +6,000 across TWO independent counters (`main` = 4,500 and `subagent` = 1,500) in the same minute!
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            run: Some(2),
            counter_id: Some("main".into()),
            persona_id: Some("ag_p2".into()),
            harness: Some("codex".into()),
            provider: Some("openai".into()),
            model: Some("gpt-5-codex".into()),
            input_tokens: Some(3_000),
            output_tokens: Some(1_500),
            context_used: Some(64_000),
            context_size: Some(128_000),
            ts_ms: Some(40_000),
            ..Default::default()
        },
    )
    .unwrap();
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            run: Some(2),
            counter_id: Some("subagent".into()),
            persona_id: Some("ag_p2".into()),
            harness: Some("codex".into()),
            provider: Some("openai".into()),
            model: Some("gpt-5-codex".into()),
            input_tokens: Some(1_000),
            output_tokens: Some(500),
            has_start_baseline: Some(true),
            ts_ms: Some(50_000),
            ..Default::default()
        },
    )
    .unwrap();

    // Check rolling 60s window at `now_ms = 70_000`:
    // Run 1 (completed!) +6,000 + Run 2 (`main` 4,500 + `subagent` 1,500) = 12,000 tokens in 60s = 12,000.0 tokens/min!
    let rep = burn_rollup::compute_burn_report(&j, &[], Some(60), Some(70_000)).unwrap();
    let team_tpm = rep["billed_usage"]["team_tokens_per_min"].as_f64().unwrap();
    assert!(
        (team_tpm - 12_000.0).abs() < 1e-6,
        "expected 12000.0 tok/min, got {team_tpm}"
    );
    assert_eq!(rep["billed_usage"]["total_tokens"], 12_000);
    assert_eq!(rep["billed_usage"]["cached_tokens"], 1_500);
    assert_eq!(rep["billed_usage"]["reasoning_tokens"], 800);

    // Verify missing reporter detection & sample ages on active runs (`run 2` vs `run 3`).
    assert_eq!(rep["reporter_coverage"]["active_runs_total"], 2);
    assert_eq!(rep["reporter_coverage"]["active_runs_reporting"], 1);
    assert_eq!(rep["reporter_coverage"]["coverage_complete"], false);
    assert_eq!(rep["reporter_coverage"]["missing_reporters"][0]["run"], 3);
    assert_eq!(
        rep["reporter_coverage"]["reporting"][0]["sample_age_ms"],
        20_000
    ); // 70_000 - 50_000

    // Context occupancy is kept strictly separate from billed token totals!
    assert_eq!(rep["context_occupancy"][0]["context_used"], 64_000);
    assert_eq!(rep["context_occupancy"][0]["context_size"], 128_000);

    // 3. Supervisor change on Ticket 2 (`sup_alpha -> sup_beta`):
    //    Prior 12,000 tokens remain attributed to `sup_alpha`, subsequent +3,000 tokens attribute to `sup_beta`!
    j.write_ticket(
        false,
        &json!({"id": t2, "action": "supervisor", "supervisor": "sup_beta"}),
        &actor,
        true,
    )
    .unwrap();
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            run: Some(2),
            counter_id: Some("main".into()),
            input_tokens: Some(5_000),
            output_tokens: Some(2_500), // cumulative 7,500 -> delta +3,000
            ts_ms: Some(65_000),
            ..Default::default()
        },
    )
    .unwrap();

    // 4. Genuine counter reset (`7,500 -> 0 -> 1,200`) + unmeasured attach + delayed completion-only!
    let reset_zero = burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            run: Some(2),
            counter_id: Some("main".into()),
            total_tokens: Some(0),
            has_start_baseline: Some(true),
            ts_ms: Some(66_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(reset_zero.counter_epoch, 2);
    assert_eq!(reset_zero.delta_total, 0);

    let unmeas = burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            counter_key: Some("attached-mid-flight".into()),
            total_tokens: Some(95_000),
            has_start_baseline: Some(false),
            ts_ms: Some(67_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(unmeas.unmeasured_initial);
    assert_eq!(unmeas.delta_total, 0); // Pre-attach 95k is NOT counted as a fake window spike!

    let delayed = burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            counter_key: Some("delayed-batch".into()),
            total_tokens: Some(1_800),
            has_start_baseline: Some(true),
            completion_only: true,
            ts_ms: Some(68_000),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(delayed.completion_only);
    assert_eq!(delayed.delta_total, 1_800);

    let rep2 = burn_rollup::compute_burn_report(&j, &[], Some(60), Some(70_000)).unwrap();
    let sups = rep2["billed_usage"]["by_supervisor"].as_array().unwrap();
    let sup_a_tok = sups
        .iter()
        .find(|s| s["supervisor_id"] == "sup_alpha")
        .unwrap()["total_tokens"]
        .as_i64()
        .unwrap();
    let sup_b_tok = sups
        .iter()
        .find(|s| s["supervisor_id"] == "sup_beta")
        .unwrap()["total_tokens"]
        .as_i64()
        .unwrap();
    assert_eq!(sup_a_tok, 12_000);
    assert_eq!(sup_b_tok, 3_000);
    assert_eq!(rep2["billed_usage"]["unmeasured_initial_count"], 1);
    assert_eq!(rep2["billed_usage"]["delayed_or_completion_only_count"], 1);

    // 5. Shared `quota_pool` grouping across 2 Google agents + single-epoch `%pt/hr` + quota reset!
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            harness: Some("agy-1".into()),
            provider: Some("google".into()),
            quota_pool: Some("google-shared".into()),
            remaining_pct: Some(80.0),
            reset_at_ms: Some(50_000_000),
            ts_ms: Some(1_000_000),
            ..Default::default()
        },
    )
    .unwrap();
    // Single sample -> remaining budget `80.0%`, burn rate MUST be `null`!
    let qp1 = burn_rollup::compute_quota_pools(&j, &[], 1_000_000).unwrap();
    assert_eq!(qp1[0].remaining_pct, Some(80.0));
    assert_eq!(qp1[0].burn_pct_per_hour, None);

    // Second agent sharing `google-shared` reports `65.0%` 30 minutes (`1_800_000 ms`) later in the SAME reset epoch!
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            harness: Some("agy-2".into()),
            provider: Some("google".into()),
            quota_pool: Some("google-shared".into()),
            remaining_pct: Some(65.0),
            reset_at_ms: Some(50_000_000),
            ts_ms: Some(2_800_000),
            ..Default::default()
        },
    )
    .unwrap();
    let qp2 = burn_rollup::compute_quota_pools(&j, &[], 2_800_000).unwrap();
    assert_eq!(qp2.len(), 1); // Grouped into ONE shared pool!
    assert_eq!(qp2[0].member_agents.len(), 2);
    assert_eq!(qp2[0].remaining_pct, Some(65.0));
    assert!((qp2[0].burn_pct_per_hour.unwrap() - 30.0).abs() < 1e-6);

    // Quota window resets (`remaining_pct = 100.0%`, new `reset_at_ms = 68_000_000`) -> fresh epoch (`burn = None`)!
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            harness: Some("agy-1".into()),
            provider: Some("google".into()),
            quota_pool: Some("google-shared".into()),
            remaining_pct: Some(100.0),
            reset_at_ms: Some(68_000_000),
            ts_ms: Some(50_001_000),
            ..Default::default()
        },
    )
    .unwrap();
    let qp3 = burn_rollup::compute_quota_pools(&j, &[], 50_001_000).unwrap();
    assert_eq!(qp3[0].remaining_pct, Some(100.0));
    assert_eq!(qp3[0].burn_pct_per_hour, None);
}
