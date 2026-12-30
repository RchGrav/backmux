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
