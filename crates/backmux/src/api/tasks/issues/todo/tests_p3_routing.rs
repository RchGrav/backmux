//! Multi-provider routing, explicit overrides, and escalation regressions.
use super::tests_p2_p3_burn_routing::setup_journal;
use super::*;
use crate::personas::store::PersonaStore;
use std::collections::BTreeMap;

#[test]
fn p3_multi_provider_routing_quota_ranking_fix_override_and_escalation_with_persona() {
    let (_tmp, store, j) = setup_journal();
    {
        let ps = PersonaStore::open(&store, true).unwrap();
        ps.create_persona("ag_77889900aabb", "amber_sentinel", "seed")
            .unwrap();
    }
    let actor = json!({"id": "account:501"});
    let doc_id = j
        .write_ticket(
            true,
            &json!({"title": "Update glossary docs wording", "priority": "low", "assignee": "amber_sentinel"}),
            &actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();
    let conc_id = j
        .write_ticket(
            true,
            &json!({"title": "Fix distributed flock deadlock race", "priority": "high", "assignee": "amber_sentinel"}),
            &actor,
            true,
        )
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap();

    // Assignment is a separate ticket operation; create does not accept assignee.
    for id in [doc_id, conc_id] {
        j.write_ticket(
            false,
            &json!({"id": id, "action": "assign", "note": "amber_sentinel"}),
            &actor,
            true,
        )
        .unwrap();
    }

    let pool = routing::default_multi_provider_pool();

    // 1. Unavailable usage/quota: routine docs ticket routes to economical `google-flash` (`low` effort),
    //    while concurrency deadlock ticket routes to `deep` / `high` effort!
    let d_doc = routing::select_for_assignment(
        &pool,
        &j,
        Some(&store),
        doc_id,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        2,
        true,
        None,
    )
    .unwrap();
    assert_eq!(d_doc.chosen_entry.name, "google-flash");
    assert_eq!(d_doc.reasoning_effort, "low");
    assert_eq!(d_doc.persona_id.as_deref(), Some("ag_77889900aabb"));
    assert!(d_doc.rationale.contains("unreported"));

    let d_conc = routing::select_for_assignment(
        &pool,
        &j,
        Some(&store),
        conc_id,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        2,
        true,
        None,
    )
    .unwrap();
    assert_eq!(d_conc.demands.recommended_tier, "deep");
    assert_eq!(d_conc.reasoning_effort, "high");

    // 2. Fix `i64::MAX / 2` bug: OpenAI reports real finite healthy capacity (`84.0%`), while Google has
    //    unknown capacity -> verified healthy `openai-codex-high` beats unknown `google-pro-deep`!
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            harness: Some("openai-codex-high".into()),
            provider: Some("openai".into()),
            quota_pool: Some("openai-default".into()),
            remaining_pct: Some(84.0),
            reset_at_ms: Some(now() + 3_600_000),
            ..Default::default()
        },
    )
    .unwrap();
    let d_real_quota = routing::select_for_assignment(
        &pool,
        &j,
        Some(&store),
        conc_id,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        2,
        true,
        None,
    )
    .unwrap();
    assert_eq!(d_real_quota.chosen_entry.name, "openai-codex-high");
    assert_eq!(d_real_quota.provider.as_deref(), Some("openai"));

    // 3. Nearly depleted quota pool (`openai-default` drops to `5.0%` remaining, `google-default` at `78.0%`)
    //    -> automatically fails over to `google-pro-deep`!
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            harness: Some("openai-codex-high".into()),
            provider: Some("openai".into()),
            quota_pool: Some("openai-default".into()),
            remaining_pct: Some(5.0),
            reset_at_ms: Some(now() + 3_600_000),
            ..Default::default()
        },
    )
    .unwrap();
    burn::ingest_observation(
        &j,
        Some(&store),
        &burn::UsageObservation {
            harness: Some("google-pro-deep".into()),
            provider: Some("google".into()),
            quota_pool: Some("google-default".into()),
            remaining_pct: Some(78.0),
            reset_at_ms: Some(now() + 3_600_000),
            ..Default::default()
        },
    )
    .unwrap();
    let d_failover = routing::select_for_assignment(
        &pool,
        &j,
        Some(&store),
        conc_id,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        2,
        true,
        None,
    )
    .unwrap();
    assert_eq!(d_failover.chosen_entry.name, "google-pro-deep");
    assert_eq!(d_failover.provider.as_deref(), Some("google"));

    // 4. Explicit operator override (`override_agent = "openai-codex-standard"`, `override_reasoning_effort = "xhigh"`)
    //    is respected and recorded!
    routing::save_ticket_override(
        &j,
        doc_id,
        &routing::TicketRoutingOverride {
            override_agent: Some("openai-codex-standard".into()),
            override_reasoning_effort: Some("xhigh".into()),
            ..Default::default()
        },
        "account:501",
    )
    .unwrap();
    let d_override = routing::select_for_assignment(
        &pool,
        &j,
        Some(&store),
        doc_id,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        2,
        true,
        None,
    )
    .unwrap();
    assert!(d_override.operator_override);
    assert_eq!(d_override.chosen_entry.name, "openai-codex-standard");
    assert_eq!(d_override.reasoning_effort, "xhigh");

    // Clear override, then record a failed attempt + Rework on `doc_id` -> automatic escalation
    // bumps `economical / low` -> `deep / high` while preserving `amber_sentinel`'s persona continuity!
    routing::save_ticket_override(
        &j,
        doc_id,
        &routing::TicketRoutingOverride::default(),
        "account:501",
    )
    .unwrap();
    attribution::upsert_attempt(
        &j,
        Some(&store),
        &attribution::AttemptRecordInput {
            issue: doc_id,
            persona_selector: Some("amber_sentinel".into()),
            harness: Some("google-flash".into()),
            provider: Some("google".into()),
            resolved_model: Some("gemini-2.5-flash".into()),
            reasoning_effort: Some("low".into()),
            outcome: Some("failed".into()),
            rework_count: Some(1),
            ..Default::default()
        },
    )
    .unwrap();
    let d_escalated = routing::select_for_assignment(
        &pool,
        &j,
        Some(&store),
        doc_id,
        pool::HarnessRole::Worker,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        None,
        2,
        true,
        None,
    )
    .unwrap();
    assert!(d_escalated.demands.escalated);
    assert_eq!(d_escalated.demands.recommended_tier, "deep");
    assert_eq!(d_escalated.reasoning_effort, "high");
    assert_eq!(d_escalated.persona_id.as_deref(), Some("ag_77889900aabb"));
    assert!(d_escalated.rationale.contains("escalated from"));
    assert!(d_escalated.rationale.contains("amber_sentinel"));
}

fn p5_ticket(j: &Journal, title: &str) -> i64 {
    j.write_ticket(true, &json!({"title": title}), &json!({"id": "test"}), true)
        .unwrap()["issue"]["id"]
        .as_i64()
        .unwrap()
}

fn p5_choose(
    j: &Journal,
    issue: i64,
    entries: &[pool::PoolEntry],
    active: &BTreeMap<String, usize>,
    selection: Option<&routing::TicketRoutingOverride>,
) -> Option<routing::RoutingDecision> {
    routing::select_for_assignment(
        entries,
        j,
        None,
        issue,
        pool::HarnessRole::Worker,
        active,
        &BTreeMap::new(),
        None,
        None,
        1,
        true,
        selection,
    )
}

fn p5_entry(name: &str, provider: &str, model: &str) -> pool::PoolEntry {
    pool::PoolEntry {
        name: name.into(),
        provider: Some(provider.into()),
        model: Some(model.into()),
        ..Default::default()
    }
}

#[test]
fn p5_helium_is_only_eligible_for_easy_work_even_with_deep_labels() {
    let (_tmp, _store, j) = setup_journal();
    let mut helium = p5_entry("helium", "google", "gemini-helium-high");
    helium.cost_tier = Some("deep".into());
    helium.reasoning_effort = Some("xhigh".into());
    let active = BTreeMap::new();
    for title in ["Fix concurrent state transitions", "Implement new endpoint"] {
        let id = p5_ticket(&j, title);
        assert!(p5_choose(&j, id, &[helium.clone()], &active, None).is_none());
        let selection = routing::TicketRoutingOverride {
            override_agent: Some("helium".into()),
            ..Default::default()
        };
        assert!(p5_choose(&j, id, &[helium.clone()], &active, Some(&selection)).is_none());
    }
    let id = p5_ticket(&j, "Update glossary docs wording");
    assert_eq!(
        p5_choose(&j, id, &[helium], &active, None)
            .unwrap()
            .chosen_entry
            .name,
        "helium"
    );
}

#[test]
fn p5_deep_work_fails_over_burn_pressure_within_capable_model_tiers() {
    let (_tmp, _store, j) = setup_journal();
    let id = p5_ticket(&j, "Fix deadlock in distributed protocol");
    let entries = vec![
        p5_entry("astra", "openai", "gpt-6-astra"),
        p5_entry("neon", "google", "gemini-4-neon"),
        p5_entry("helium", "google", "gemini-helium-high"),
        pool::PoolEntry {
            cost_tier: Some("standard".into()),
            ..p5_entry("standard", "other", "configured-standard")
        },
    ];
    let active = BTreeMap::new();
    assert_eq!(
        p5_choose(&j, id, &entries, &active, None)
            .unwrap()
            .chosen_entry
            .name,
        "astra"
    );
    let ts = now();
    for (at, remaining) in [(ts - 3_600_000, 95.0), (ts, 60.0)] {
        burn::ingest_observation(
            &j,
            None,
            &burn::UsageObservation {
                harness: Some("astra".into()),
                provider: Some("openai".into()),
                remaining_pct: Some(remaining),
                reset_at_ms: Some(ts + 7_200_000),
                ts_ms: Some(at),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let decision = p5_choose(&j, id, &entries, &active, None).unwrap();
    assert_eq!(decision.chosen_entry.name, "neon");
    assert!(decision.rationale.contains("burn predicts exhaustion"));
    assert_eq!(
        decision.candidates_considered[2]["skipped"],
        "insufficient_quality"
    );
    assert_eq!(
        decision.candidates_considered[3]["skipped"],
        "insufficient_quality"
    );
    pool::record_quota(
        &j,
        "neon",
        &pool::QuotaRow {
            remaining: Some(0),
            exhausted: true,
            ..Default::default()
        },
    )
    .unwrap();
    // Burning capacity is preferable to silently downgrading a deep task.
    assert_eq!(
        p5_choose(&j, id, &entries, &active, None)
            .unwrap()
            .chosen_entry
            .name,
        "astra"
    );
    pool::record_quota(
        &j,
        "astra",
        &pool::QuotaRow {
            remaining: Some(0),
            exhausted: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(p5_choose(&j, id, &entries, &active, None).is_none());
    assert!(p5_choose(
        &j,
        id,
        &[p5_entry("astra-next", "openai", "gpt-6.3-astra")],
        &active,
        None
    )
    .is_some());
}

#[test]
fn p5_interactive_agent_keeps_actual_settings_and_accepts_only_one_attempt() {
    let (_tmp, _store, j) = setup_journal();
    let id = p5_ticket(&j, "Fix protocol concurrency");
    let entry = pool::PoolEntry {
        existing_agent: Some("amber_sentinel".into()),
        reasoning_effort: Some("high".into()),
        max_concurrent: Some(8),
        ..p5_entry("interactive-astra", "openai", "gpt-6-astra")
    };
    let active = BTreeMap::new();
    // Repeated rework recommends xhigh, but cannot silently reconfigure a pane.
    attribution::upsert_attempt(
        &j,
        None,
        &attribution::AttemptRecordInput {
            issue: id,
            rework_count: Some(2),
            ..Default::default()
        },
    )
    .unwrap();
    let entries = [entry];
    let decision = p5_choose(&j, id, &entries, &active, None).unwrap();
    assert_eq!(decision.demands.recommended_effort, "xhigh");
    assert_eq!(decision.reasoning_effort, "high");
    assert_eq!(
        decision.chosen_entry.reasoning_effort.as_deref(),
        Some("high")
    );
    assert_eq!(decision.target_model.as_deref(), Some("gpt-6-astra"));
    let busy = BTreeMap::from([("interactive-astra".into(), 1)]);
    assert!(p5_choose(&j, id, &entries, &busy, None).is_none());
    for selection in [
        routing::TicketRoutingOverride {
            override_model: Some("gpt-6.3-astra".into()),
            ..Default::default()
        },
        routing::TicketRoutingOverride {
            override_reasoning_effort: Some("xhigh".into()),
            ..Default::default()
        },
    ] {
        assert!(p5_choose(&j, id, &entries, &active, Some(&selection)).is_none());
    }
    let matching = routing::TicketRoutingOverride {
        override_model: Some("gpt-6-astra".into()),
        override_reasoning_effort: Some("high".into()),
        ..Default::default()
    };
    assert!(p5_choose(&j, id, &entries, &active, Some(&matching)).is_some());
}

#[test]
fn p5_unknown_interactive_effort_remains_unknown() {
    let (_tmp, _store, j) = setup_journal();
    let id = p5_ticket(&j, "Update docs wording");
    let entry = pool::PoolEntry {
        mode: Some(pool::RunnerKind::Interactive),
        ..p5_entry("existing", "openai", "gpt-6-astra")
    };
    let decision = p5_choose(&j, id, &[entry], &BTreeMap::new(), None).unwrap();
    assert_eq!(decision.reasoning_effort, "unknown");
    assert_eq!(decision.chosen_entry.reasoning_effort, None);
}
