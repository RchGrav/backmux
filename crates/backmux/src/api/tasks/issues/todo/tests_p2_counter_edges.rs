//! Counter replay, partial payload, historical attribution, and quota chronology regressions.
use super::*;
use std::os::unix::fs::PermissionsExt;

fn journal() -> (tempfile::TempDir, Journal) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&dir.path().join("scope.sqlite"), true).unwrap();
    (dir, j)
}

fn observe(j: &Journal, obs: burn::UsageObservation) -> burn::IngestReceipt {
    burn::ingest_observation(j, None, &obs).unwrap()
}

fn counter(ts_ms: i64, total: i64) -> burn::UsageObservation {
    burn::UsageObservation {
        counter_key: Some("stable-session-counter".into()),
        total_tokens: Some(total),
        has_start_baseline: Some(true),
        ts_ms: Some(ts_ms),
        ..Default::default()
    }
}

#[test]
fn stale_reconnect_reports_do_not_reset_or_recount_a_counter() {
    let (_dir, j) = journal();
    assert_eq!(observe(&j, counter(10_000, 100)).delta_total, 100);
    assert_eq!(observe(&j, counter(20_000, 200)).delta_total, 100);
    let stale = observe(&j, counter(10_000, 100));
    assert!(stale.duplicate_ignored);
    assert_eq!(stale.counter_epoch, 1);
    assert_eq!(stale.delta_total, 0);
    assert_eq!(observe(&j, counter(30_000, 300)).delta_total, 100);
    let report = burn_rollup::compute_burn_report(&j, &[], Some(60), Some(40_000)).unwrap();
    assert_eq!(report["billed_usage"]["total_tokens"], 300);
}

#[test]
fn subset_and_partial_reports_do_not_create_false_resets() {
    let (_dir, j) = journal();
    let mut first = counter(10_000, 150);
    first.input_tokens = Some(100);
    first.output_tokens = Some(50);
    observe(&j, first);
    let mut subset = counter(20_000, 0);
    subset.total_tokens = None;
    subset.cached_tokens = Some(30);
    let got = observe(&j, subset);
    assert_eq!(got.counter_epoch, 1);
    assert_eq!(got.delta_total, 0);
    assert_eq!(got.delta_cached, 30);
    let mut partial = counter(30_000, 0);
    partial.total_tokens = None;
    partial.input_tokens = Some(120);
    let got = observe(&j, partial);
    assert_eq!(got.counter_epoch, 1);
    assert_eq!(got.delta_input, 20);
    assert_eq!(got.delta_total, 20);
    assert_eq!(observe(&j, counter(40_000, 180)).delta_total, 10);
}

#[test]
fn context_only_initial_observation_does_not_imply_token_baseline() {
    let (_dir, j) = journal();
    let mut context = counter(10_000, 0);
    context.total_tokens = None;
    context.context_used = Some(100);
    observe(&j, context);
    let mut attached = counter(20_000, 10_000);
    attached.has_start_baseline = Some(false);
    let got = observe(&j, attached);
    assert_eq!(got.delta_total, 0);
    assert!(got.unmeasured_initial);
    assert_eq!(observe(&j, counter(30_000, 10_050)).delta_total, 50);
}

#[test]
fn replayed_explicit_reset_is_idempotent() {
    let (_dir, j) = journal();
    observe(&j, counter(10_000, 100));
    let mut reset = counter(20_000, 20);
    reset.explicit_reset = true;
    let got = observe(&j, reset.clone());
    assert_eq!(got.counter_epoch, 2);
    assert_eq!(got.delta_total, 20);
    let duplicate = observe(&j, reset);
    assert_eq!(duplicate.counter_epoch, 2);
    assert_eq!(duplicate.delta_total, 0);
    assert!(duplicate.duplicate_ignored);
}

#[test]
fn previously_unsupervised_usage_is_not_reassigned_retroactively() {
    let (_dir, j) = journal();
    let actor = json!({"id": "account:501"});
    let issue = j
        .write_ticket(true, &json!({"title": "usage history"}), &actor, true)
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    let mut first = counter(10_000, 100);
    first.issue = Some(issue);
    observe(&j, first);
    j.write_ticket(
        false,
        &json!({"id": issue, "action": "supervisor", "supervisor": "new_supervisor"}),
        &actor,
        true,
    )
    .unwrap();
    observe(&j, counter(20_000, 200));
    let report = burn_rollup::compute_burn_report(&j, &[], Some(60), Some(30_000)).unwrap();
    let supervisors = report["billed_usage"]["by_supervisor"].as_array().unwrap();
    assert!(supervisors
        .iter()
        .any(|row| row["supervisor_id"] == "unsupervised" && row["total_tokens"] == 100));
    assert!(supervisors
        .iter()
        .any(|row| row["supervisor_id"] == "new_supervisor" && row["total_tokens"] == 100));
}

#[test]
fn delayed_quota_reports_preserve_latest_capacity_and_shared_pool_identity() {
    let (_dir, j) = journal();
    for (ts, pct) in [(1_000_000, 80.0), (2_800_000, 65.0), (1_900_000, 72.5)] {
        observe(
            &j,
            burn::UsageObservation {
                harness: Some("codex-worker".into()),
                provider: Some("openai".into()),
                quota_pool: Some("shared-account".into()),
                remaining_pct: Some(pct),
                reset_at_ms: Some(50_000_000),
                ts_ms: Some(ts),
                ..Default::default()
            },
        );
    }
    let pools = burn_rollup::compute_quota_pools(&j, &[], 2_800_000).unwrap();
    assert_eq!(pools.len(), 1);
    assert_eq!(pools[0].quota_pool, "shared-account");
    assert_eq!(pools[0].remaining_pct, Some(65.0));
    assert_eq!(pools[0].burn_pct_per_hour, Some(30.0));
    let earlier = burn_rollup::compute_quota_pools(&j, &[], 1_000_000).unwrap();
    assert_eq!(earlier[0].remaining_pct, Some(80.0));
    assert_eq!(earlier[0].burn_pct_per_hour, None);
}

#[test]
fn unspecified_quota_pool_preserves_explicit_pool_on_later_samples() {
    let (_dir, j) = journal();
    let mut first = counter(10_000, 100);
    first.provider = Some("openai".into());
    first.quota_pool = Some("paid-account".into());
    first.remaining_pct = Some(80.0);
    observe(&j, first);
    let mut second = counter(20_000, 200);
    second.remaining_pct = Some(70.0);
    observe(&j, second);
    let pools = burn_rollup::compute_quota_pools(&j, &[], 20_000).unwrap();
    assert_eq!(pools.len(), 1);
    assert_eq!(pools[0].quota_pool, "paid-account");
    assert_eq!(pools[0].remaining_pct, Some(70.0));
}

#[test]
fn token_state_and_increment_commit_atomically() {
    let (_dir, j) = journal();
    j.db.execute_batch("CREATE TRIGGER reject_increment BEFORE INSERT ON todo_token_increments BEGIN SELECT RAISE(ABORT, 'simulated write failure'); END;").unwrap();
    assert!(burn::ingest_observation(&j, None, &counter(10_000, 100)).is_err());
    j.db.execute_batch("DROP TRIGGER reject_increment;")
        .unwrap();
    assert_eq!(observe(&j, counter(10_000, 100)).delta_total, 100);
}

fn run(j: &Journal) -> i64 {
    let actor = json!({"id": "account:501"});
    let issue = j
        .write_ticket(true, &json!({"title": "managed usage"}), &actor, true)
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    j.db.execute("INSERT INTO todo_runs(run,issue,revision,owner,role,agent,attempt,status,started_ms,session)
        VALUES(1,?1,0,'owner','implementation','codex-worker',0,'running',10000,'managed-session')", [issue]).unwrap();
    issue
}

#[test]
fn lifetime_usage_survives_counter_resets_and_duplicate_reports() {
    let (_dir, j) = journal();
    let issue = run(&j);
    burn::seed_run_baseline(&j, 1, issue, 10_000, &burn::UsageObservation::default());
    for (ts, total) in [(20_000, 100), (30_000, 0), (40_000, 20), (50_000, 20)] {
        let mut obs = counter(ts, total);
        obs.counter_key = None;
        obs.run = Some(1);
        observe(&j, obs);
    }
    assert_eq!(j.usage(1).unwrap()["total_tokens"], 120);
    let report = burn_rollup::compute_burn_report(&j, &[], Some(60), Some(60_000)).unwrap();
    assert_eq!(report["billed_usage"]["total_tokens"], 120);
}

#[test]
fn fresh_session_adopts_managed_baseline_without_duplicate_counter() {
    let (_dir, j) = journal();
    let issue = run(&j);
    burn::seed_run_baseline(&j, 1, issue, 10_000, &burn::UsageObservation::default());
    let mut obs = counter(20_000, 100);
    obs.counter_key = None;
    obs.run = Some(1);
    obs.session_id = Some("managed-session".into());
    obs.has_start_baseline = None;
    let receipt = observe(&j, obs);
    assert_eq!(receipt.delta_total, 100);
    assert!(!receipt.unmeasured_initial);
    let counters: i64 =
        j.db.query_row(
            "SELECT COUNT(*) FROM todo_counter_state WHERE run=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(counters, 1);
}

#[test]
fn expired_quota_is_unknown_until_provider_reports_new_budget() {
    let (_dir, j) = journal();
    observe(
        &j,
        burn::UsageObservation {
            harness: Some("codex-worker".into()),
            remaining_pct: Some(0.0),
            remaining_units: Some(0),
            limit_units: Some(100),
            reset_at_ms: Some(20_000),
            ts_ms: Some(10_000),
            ..Default::default()
        },
    );
    let pools = burn_rollup::compute_quota_pools(&j, &[], 30_000).unwrap();
    assert_eq!(pools[0].remaining_pct, None);
    assert_eq!(pools[0].remaining_units, None);
    assert_eq!(pools[0].burn_pct_per_hour, None);
    assert!(!pools[0].exhausted);
}

#[test]
fn snapshot_ignores_usage_and_quota_from_another_session() {
    let (dir, j) = journal();
    run(&j);
    drop(j);
    let path = dir.path().join("scope.sqlite");
    snapshot::observe(
        &path,
        1,
        &json!([{"params": {
            "sessionId": "wrong-session", "update": {
                "sessionUpdate": "rate_limit_update", "remaining": 0,
                "input_tokens": 100, "total_tokens": 100
            }
        }}]),
    )
    .unwrap();
    let j = open(&path, false).unwrap();
    for table in [
        "todo_usage",
        "todo_counter_state",
        "todo_quota_pool_samples",
        "todo_quota",
    ] {
        let count: i64 =
            j.db.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap();
        assert_eq!(count, 0, "unrelated session mutated {table}");
    }
}

#[test]
fn incomplete_components_do_not_replace_an_authoritative_reported_total() {
    let (_dir, j) = journal();
    let mut first = counter(10_000, 1_000);
    first.input_tokens = Some(100);
    first.output_tokens = Some(50);
    observe(&j, first);
    let mut partial = counter(20_000, 0);
    partial.total_tokens = None;
    partial.input_tokens = Some(120);
    let receipt = observe(&j, partial);
    assert_eq!(receipt.counter_epoch, 1);
    assert_eq!(receipt.delta_total, 20);
    assert_eq!(observe(&j, counter(30_000, 1_050)).delta_total, 30);
}

#[test]
fn explicit_zero_reset_supplies_a_baseline_for_later_components() {
    let (_dir, j) = journal();
    observe(&j, counter(10_000, 100));
    observe(&j, counter(20_000, 0));
    let mut partial = counter(30_000, 0);
    partial.total_tokens = None;
    partial.input_tokens = Some(10);
    partial.output_tokens = Some(5);
    let receipt = observe(&j, partial);
    assert_eq!(receipt.counter_epoch, 2);
    assert_eq!(receipt.delta_total, 15);
}

#[test]
fn provider_case_change_preserves_custom_quota_pool() {
    let (_dir, j) = journal();
    let mut first = counter(10_000, 100);
    first.provider = Some("OpenAI".into());
    first.quota_pool = Some("paid-account".into());
    first.remaining_pct = Some(80.0);
    observe(&j, first);
    let mut second = counter(20_000, 200);
    second.provider = Some("openai".into());
    second.remaining_pct = Some(70.0);
    observe(&j, second);
    let pools = burn_rollup::compute_quota_pools(&j, &[], 20_000).unwrap();
    assert_eq!(pools.len(), 1);
    assert_eq!(pools[0].quota_pool, "paid-account");
    assert_eq!(pools[0].remaining_pct, Some(70.0));
}
