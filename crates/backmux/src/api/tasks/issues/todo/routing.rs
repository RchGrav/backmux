//! Multi-provider (Google + OpenAI + configured local harnesses) assignment
//! selector, shared `quota_pool` ranking (fixing `i64::MAX / 2` unknown-fallback
//! dominance), explicit operator overrides, automatic escalations, and persona
//! continuity (`P3` / `#205`).
use super::*;
use serde::Serialize;
use std::collections::BTreeMap;

#[cfg(test)]
pub(super) use super::routing_demands::default_multi_provider_pool;
pub(super) use super::routing_demands::SCHEMA;
pub(super) use super::routing_demands::{
    classify_issue_family_and_complexity, classify_task_demands, load_ticket_override,
    save_ticket_override, TaskDemands, TicketRoutingOverride,
};

fn entry_tier(entry: &pool::PoolEntry) -> &'static str {
    if is_helium(entry) {
        return "economical";
    }
    if let Some(ref ct) = entry.cost_tier {
        match ct.trim().to_ascii_lowercase().as_str() {
            "economical" | "low" | "fast" => return "economical",
            "deep" | "high" | "frontier" => return "deep",
            "standard" | "medium" => return "standard",
            _ => {}
        }
    }
    if let Some(ref eff) = entry.reasoning_effort {
        match eff.trim().to_ascii_lowercase().as_str() {
            "low" => return "economical",
            "high" | "xhigh" => return "deep",
            "medium" => return "standard",
            _ => {}
        }
    }
    if let Some(ref m) = entry.model {
        let ml = m.to_ascii_lowercase();
        if ml.contains("flash")
            || ml.split(['-', '_', ':', '.']).any(|part| part == "mini")
            || ml.contains("lite")
            || ml.contains("haiku")
        {
            return "economical";
        }
        if ["pro", "o3", "opus", "xhigh", "astra", "neon"]
            .iter()
            .any(|family| ml.contains(family))
        {
            return "deep";
        }
    }
    "standard"
}

fn is_helium(entry: &pool::PoolEntry) -> bool {
    entry
        .model
        .as_deref()
        .is_some_and(|model| model.to_ascii_lowercase().contains("gemini-helium"))
}

fn is_interactive(entry: &pool::PoolEntry) -> bool {
    entry.effective_runner(pool::RunnerKind::Acp) == pool::RunnerKind::Interactive
}

fn effective_selection(
    entry: &pool::PoolEntry,
    selection: Option<&TicketRoutingOverride>,
) -> pool::PoolEntry {
    let mut effective = entry.clone();
    if !is_interactive(entry) {
        if let Some(selection) = selection {
            if let Some(model) = &selection.override_model {
                effective.model = Some(model.clone());
            }
            if let Some(effort) = &selection.override_reasoning_effort {
                effective.reasoning_effort = Some(effort.clone());
            }
        }
    }
    effective
}

fn tier_distance(want: &str, have: &str) -> u8 {
    let rank = |t: &str| match t {
        "economical" => 0i8,
        "deep" => 2i8,
        _ => 1i8,
    };
    let (rw, rh) = (rank(want), rank(have));
    if rw == rh {
        0
    } else if rw > rh {
        ((rw - rh) as u8).saturating_mul(2)
    } else {
        (rh - rw) as u8
    }
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct RoutingDecision {
    pub chosen_entry: pool::PoolEntry,
    pub provider: Option<String>,
    pub target_model: Option<String>,
    pub reasoning_effort: String,
    pub quota_pool: Option<String>,
    pub persona_id: Option<String>,
    pub persona_name: Option<String>,
    pub demands: TaskDemands,
    pub operator_override: bool,
    pub rationale: String,
    pub candidates_considered: Vec<Value>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn select_for_assignment(
    pool_entries: &[pool::PoolEntry],
    j: &Journal,
    store_dir: Option<&Path>,
    issue_id: i64,
    wanted_role: pool::HarnessRole,
    active_counts: &BTreeMap<String, usize>,
    host_counts: &BTreeMap<String, usize>,
    max_per_host: Option<usize>,
    exclude_agent: Option<&str>,
    _remaining_subtasks: i64,
    require_distinct: bool,
    inline_override: Option<&TicketRoutingOverride>,
) -> Option<RoutingDecision> {
    let pool_slice = pool_entries;

    let role_str = match wanted_role {
        pool::HarnessRole::Reviewer => "reviewer",
        pool::HarnessRole::Orchestrator => "supervisor_review",
        _ => "implementer",
    };
    let demands = classify_task_demands(j, issue_id, role_str);
    let stored_ov = load_ticket_override(j, issue_id);
    let active_ov = inline_override
        .filter(|o| o.is_any_set())
        .or(stored_ov.as_ref());

    let summary = j.summary(issue_id).unwrap_or_default();
    let persona_sel = active_ov
        .and_then(|o| o.override_persona.as_deref())
        .or_else(|| {
            (wanted_role == pool::HarnessRole::Worker)
                .then(|| summary["assignee"].as_str())
                .flatten()
        });
    let (cont_pid, cont_pname) =
        attribution::resolve_persona_identity_readonly(store_dir, persona_sel);

    let now_ms = now();
    let qpools = burn_rollup::compute_quota_pools(j, pool_slice, now_ms).unwrap_or_default();
    let qpool_map: BTreeMap<String, &burn_rollup::QuotaPoolState> =
        qpools.iter().map(|q| (q.quota_pool.clone(), q)).collect();

    type Rank = (u8, u8, u8, u8, usize, usize);
    type Scored = (usize, Rank, Value, Option<String>, Option<String>);
    let mut scored: Vec<Scored> = Vec::new();
    let mut consider_log = Vec::new();

    for (idx, entry) in pool_slice.iter().enumerate() {
        if !entry.accepts_role(wanted_role) {
            continue;
        }
        if let (Some(h), Some(cap)) = (&entry.host, max_per_host) {
            if host_counts.get(h).copied().unwrap_or(0) >= cap {
                continue;
            }
        }
        if require_distinct
            && matches!(
                wanted_role,
                pool::HarnessRole::Reviewer | pool::HarnessRole::Orchestrator
            )
            && exclude_agent.is_some_and(|ex| !ex.is_empty() && entry.name == ex)
        {
            continue;
        }
        let active = active_counts.get(&entry.name).copied().unwrap_or(0);
        if (is_interactive(entry) && active >= 1)
            || entry.max_concurrent.is_some_and(|cap| active >= cap)
        {
            continue;
        }

        let prov = burn::infer_provider(
            entry.provider.as_deref(),
            entry.harness.as_deref().or(Some(&entry.name)),
            entry.model.as_deref(),
        );
        let qpool_name = burn::default_quota_pool(
            entry.quota_pool.as_deref(),
            prov.as_deref(),
            entry.harness.as_deref().or(Some(&entry.name)),
        );
        let qstate = qpool_name
            .as_deref()
            .and_then(|qp| qpool_map.get(qp).copied());
        let direct_q = pool::load_quota(j, &entry.name);

        if pool::is_exhausted(direct_q.as_ref(), now_ms) || qstate.is_some_and(|qs| qs.exhausted) {
            consider_log.push(json!({
                "agent": entry.name, "provider": prov, "quota_pool": qpool_name, "skipped": "quota_exhausted"
            }));
            continue;
        }

        if let Some(ov) = active_ov {
            let agent_matches = ov.override_agent.as_ref().is_none_or(|want| {
                entry.name.eq_ignore_ascii_case(want)
                    || entry
                        .harness
                        .as_deref()
                        .is_some_and(|h| h.eq_ignore_ascii_case(want))
            });
            let provider_matches = ov.override_provider.as_ref().is_none_or(|want| {
                prov.as_deref()
                    .is_some_and(|p| p.eq_ignore_ascii_case(want))
            });
            let model_matches = ov.override_model.as_ref().is_none_or(|want| {
                if is_interactive(entry) {
                    entry
                        .model
                        .as_deref()
                        .is_some_and(|m| m.eq_ignore_ascii_case(want))
                } else if let Some(provider) = burn::infer_provider(None, None, Some(want)) {
                    prov.as_deref() == Some(provider.as_str())
                } else {
                    ov.override_agent.is_some()
                        || ov.override_provider.is_some()
                        || entry
                            .model
                            .as_deref()
                            .is_some_and(|m| m.eq_ignore_ascii_case(want))
                }
            });
            let effort_matches = !is_interactive(entry)
                || ov.override_reasoning_effort.as_ref().is_none_or(|want| {
                    entry
                        .reasoning_effort
                        .as_deref()
                        .is_some_and(|effort| effort.eq_ignore_ascii_case(want))
                });
            if !agent_matches || !provider_matches || !model_matches || !effort_matches {
                consider_log
                    .push(json!({"agent": entry.name, "skipped": "operator_selection_mismatch"}));
                continue;
            }
        }

        let effective = effective_selection(entry, active_ov);
        let etier = entry_tier(&effective);
        // Legacy entries without model/tier information remain eligible. Known
        // insufficient tiers cannot become capable merely because quota is free.
        let known_tier = effective.model.is_some()
            || effective.cost_tier.is_some()
            || effective.reasoning_effort.is_some();
        let insufficient_tier = matches!(
            (demands.recommended_tier, etier),
            ("deep", "standard" | "economical") | ("standard", "economical")
        );
        if (is_helium(&effective) && !matches!(demands.complexity.as_str(), "low" | "easy"))
            || (known_tier && insufficient_tier)
        {
            consider_log.push(json!({
                "agent": entry.name, "tier": etier, "skipped": "insufficient_quality"
            }));
            continue;
        }

        let headroom = direct_q.as_ref().and_then(|q| q.context_headroom);
        let low_headroom = match (entry.min_context_headroom, headroom) {
            (Some(min), Some(cur)) if cur < min => 1u8,
            _ => 0u8,
        };
        let capacity = pool::capacity_state(entry, direct_q.as_ref(), qstate, now_ms);
        let rem_pct = capacity.remaining_pct;
        let rem_units = capacity.remaining_units;
        let nearly_depleted = capacity.nearly_depleted;
        let depletion_penalty = u8::from(nearly_depleted || capacity.burn_risk) * 2;

        let t_dist = if active_ov
            .is_some_and(|o| o.override_agent.is_some() || o.override_model.is_some())
        {
            0
        } else {
            tier_distance(demands.recommended_tier, etier)
        };
        let strength_miss = if entry.strengths.is_empty()
            || entry
                .strengths
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&demands.task_family))
        {
            0u8
        } else {
            1u8
        };

        let rank: Rank = (
            depletion_penalty.saturating_add(low_headroom),
            t_dist,
            strength_miss,
            u8::from(!capacity.observed),
            active,
            idx,
        );
        let summary_val = json!({
            "agent": entry.name, "provider": prov, "model": entry.model, "tier": etier,
            "quota_pool": qpool_name, "remaining_pct": rem_pct, "remaining_units": rem_units,
            "nearly_depleted": nearly_depleted, "burn_risk": capacity.burn_risk,
            "burn_pct_per_hour": qstate.and_then(|q| q.burn_pct_per_hour),
            "tier_distance": t_dist, "active_runs": active,
        });
        consider_log.push(summary_val.clone());
        scored.push((idx, rank, summary_val, prov, qpool_name));
    }

    scored.sort_by_key(|(_, r, _, _, _)| *r);
    let (win_idx, _, win_meta, win_prov, win_qpool) = scored.into_iter().next()?;
    let mut chosen = effective_selection(&pool_slice[win_idx], active_ov);
    let op_override = active_ov.is_some();
    let chosen_model = chosen.model.clone();
    let chosen_effort = if is_interactive(&chosen) {
        chosen
            .reasoning_effort
            .clone()
            .unwrap_or_else(|| "unknown".into())
    } else {
        active_ov
            .and_then(|o| o.override_reasoning_effort.clone())
            .or_else(|| {
                if demands.escalated {
                    Some(demands.recommended_effort.to_string())
                } else {
                    chosen.reasoning_effort.clone()
                }
            })
            .unwrap_or_else(|| demands.recommended_effort.to_string())
    };
    if !is_interactive(&chosen) {
        chosen.reasoning_effort = Some(chosen_effort.clone());
    }

    let quota_note = if let Some(pct) = win_meta["remaining_pct"].as_f64() {
        format!(
            "pool '{}' at {:.1}% remaining",
            win_qpool.as_deref().unwrap_or("default"),
            pct
        )
    } else if let Some(u) = win_meta["remaining_units"].as_i64() {
        format!(
            "pool '{}' with {} remaining units",
            win_qpool.as_deref().unwrap_or("default"),
            u
        )
    } else {
        "usage/quota telemetry unreported (unknown)".into()
    };

    let mut rationale_parts = Vec::new();
    if op_override {
        rationale_parts.push("Explicit operator selection respected".to_string());
    } else {
        rationale_parts.push(format!(
            "Matched {} ({} complexity) -> {} tier / {} effort on {} ({})",
            demands.task_family,
            demands.complexity,
            demands.recommended_tier,
            chosen_effort,
            chosen.name,
            win_prov.as_deref().unwrap_or("local")
        ));
    }
    rationale_parts.push(quota_note);
    if !op_override && consider_log.iter().any(|c| c["burn_risk"] == true) {
        rationale_parts.push(
            "Account-window burn predicts exhaustion before reset; preferred available capacity"
                .into(),
        );
    }
    if !op_override && consider_log.iter().any(|c| c["nearly_depleted"] == true) {
        rationale_parts
            .push("Avoided nearly depleted quota where alternatives are available".into());
    }
    if let Some(ref esc) = demands.escalated_from {
        rationale_parts.push(format!("escalated from {esc}"));
    }
    if let Some(ref pname) = cont_pname.as_ref().or(cont_pid.as_ref()) {
        rationale_parts.push(format!("preserving persona continuity for {pname}"));
    }

    Some(RoutingDecision {
        chosen_entry: chosen,
        provider: win_prov,
        target_model: chosen_model,
        reasoning_effort: chosen_effort,
        quota_pool: win_qpool,
        persona_id: cont_pid,
        persona_name: cont_pname,
        demands,
        operator_override: op_override,
        rationale: rationale_parts.join("; "),
        candidates_considered: consider_log,
    })
}
