//! Routing constraints and observed capacity regressions.
use super::*;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;

fn choose(
    j: &Journal,
    issue: i64,
    entries: &[pool::PoolEntry],
    selection: Option<&routing::TicketRoutingOverride>,
) -> Option<routing::RoutingDecision> {
    routing::select_for_assignment(
        entries,
        j,
        None,
        issue,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        1,
        true,
        selection,
    )
}

fn ticket(j: &Journal) -> i64 {
    j.write_ticket(
        true,
        &json!({"title": "Update docs"}),
        &json!({"id": "test"}),
        true,
    )
    .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap()
}

fn configured_pool() -> Vec<pool::PoolEntry> {
    [
        ("google", "agy", "gemini-test"),
        ("openai", "codex", "gpt-test"),
    ]
    .into_iter()
    .map(|(provider, harness, model)| pool::PoolEntry {
        name: harness.into(),
        harness: Some(harness.into()),
        provider: Some(provider.into()),
        model: Some(model.into()),
        cost_tier: Some("economical".into()),
        ..Default::default()
    })
    .collect()
}

#[test]
fn unavailable_explicit_selection_does_not_silently_switch_providers() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&tmp.path().join("scope.sqlite"), true).unwrap();
    let id = ticket(&j);
    let entries = configured_pool();
    let selection = routing::TicketRoutingOverride {
        override_provider: Some("openai".into()),
        override_model: Some("gpt-selected".into()),
        ..Default::default()
    };
    let decision = choose(&j, id, &entries, Some(&selection)).unwrap();
    assert_eq!(decision.provider.as_deref(), Some("openai"));
    assert_eq!(decision.target_model.as_deref(), Some("gpt-selected"));
    pool::record_quota(
        &j,
        "codex",
        &pool::QuotaRow {
            exhausted: true,
            remaining: Some(0),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(choose(&j, id, &entries, Some(&selection)).is_none());
    assert_eq!(
        choose(&j, id, &entries, None).unwrap().provider.as_deref(),
        Some("google")
    );
}

#[test]
fn projected_quota_burn_shifts_work_to_codex_before_near_depletion() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&tmp.path().join("scope.sqlite"), true).unwrap();
    let id = ticket(&j);
    let entries = configured_pool();
    let ts = now();
    for (at, remaining) in [(ts - 3_600_000, 95.0), (ts, 60.0)] {
        burn::ingest_observation(
            &j,
            None,
            &burn::UsageObservation {
                harness: Some("agy".into()),
                provider: Some("google".into()),
                remaining_pct: Some(remaining),
                reset_at_ms: Some(ts + 7_200_000),
                ts_ms: Some(at),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let decision = choose(&j, id, &entries, None).unwrap();
    assert_eq!(decision.provider.as_deref(), Some("openai"));
    assert_eq!(decision.candidates_considered[0]["burn_risk"], true);
    // A valid operator choice still takes precedence over soft burn pressure.
    let selection = routing::TicketRoutingOverride {
        override_provider: Some("google".into()),
        ..Default::default()
    };
    assert_eq!(
        choose(&j, id, &entries, Some(&selection))
            .unwrap()
            .provider
            .as_deref(),
        Some("google")
    );
}

#[test]
fn capacity_does_not_treat_configured_limit_as_measured_remaining() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&tmp.path().join("scope.sqlite"), true).unwrap();
    let id = ticket(&j);
    let mut entries = configured_pool();
    entries[0].quota_limit = Some(1_000_000);
    pool::record_quota(
        &j,
        "codex",
        &pool::QuotaRow {
            remaining: Some(10),
            quota_limit: Some(20),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        choose(&j, id, &entries, None).unwrap().provider.as_deref(),
        Some("openai")
    );
}

#[test]
fn a_failed_run_and_its_attribution_count_as_one_failure() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&tmp.path().join("scope.sqlite"), true).unwrap();
    let id = ticket(&j);
    j.db.execute(
        "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms)
         VALUES(?1,0,'test','implementation','agy',0,'failed',1)",
        [id],
    )
    .unwrap();
    let run = j.db.last_insert_rowid();
    attribution::upsert_attempt(
        &j,
        None,
        &attribution::AttemptRecordInput {
            issue: id,
            run: Some(run),
            outcome: Some("failed".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let demand = routing::classify_task_demands(&j, id, "implementation");
    assert_eq!(demand.prior_failures, 1);
    assert_eq!(demand.recommended_effort, "medium");
}

#[test]
fn empty_configuration_does_not_invent_available_providers() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let j = open(&tmp.path().join("scope.sqlite"), true).unwrap();
    assert!(choose(&j, ticket(&j), &[], None).is_none());
}
