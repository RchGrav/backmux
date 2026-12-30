//! Structured `P1`–`P3` usage, rolling token/min burn, shared quota-pool
//! windows, context occupancy gauges, and active reporter coverage rendering
//! for the native floating Todo panel (`#203`, `#204`, `#205`).
use super::render::clip;
use super::{
    HitTarget, TodoPanel, ROLE_ACCENT, ROLE_DIM, ROLE_HUNK, ROLE_NORMAL, ROLE_OK, ROLE_WARN,
};
use serde_json::Value;

impl TodoPanel {
    pub(super) fn append_usage_detail(
        &self,
        out: &mut Vec<(String, u8, Option<HitTarget>)>,
        issue_id: i64,
        width: usize,
    ) {
        let burn = &self.status["burn"];
        let billed = &burn["billed_usage"];
        let win_s = burn["window_sec"].as_i64().unwrap_or(300);

        out.push((
            format!("Rolling Token Burn ({}s common wall window)", win_s),
            ROLE_ACCENT,
            None,
        ));
        if billed.is_object() {
            let team_tpm = billed["team_tokens_per_min"].as_f64().unwrap_or(0.0);
            let tin = billed["input_tokens"].as_i64().unwrap_or(0);
            let tout = billed["output_tokens"].as_i64().unwrap_or(0);
            let tcach = billed["cached_tokens"].as_i64().unwrap_or(0);
            let treas = billed["reasoning_tokens"].as_i64().unwrap_or(0);
            let ttot = billed["total_tokens"].as_i64().unwrap_or(0);
            for summary in [
                format!("Team rate: {team_tpm:.1} tok/min · window total {ttot}"),
                format!("Input: {tin} · output: {tout}"),
                format!("Cached: {tcach} · reasoning: {treas}"),
            ] {
                for line in super::render_detail::wrap_text(&summary, width.saturating_sub(2)) {
                    out.push((format!("  {line}"), ROLE_NORMAL, None));
                }
            }
            for (heading, key, id_field) in [
                ("Recent consumers by persona:", "by_persona", "persona_id"),
                ("By provider:", "by_provider", "provider"),
                ("By model:", "by_model", "model"),
                ("By supervisor:", "by_supervisor", "supervisor_id"),
            ] {
                if let Some(arr) = billed[key].as_array().filter(|a| !a.is_empty()) {
                    out.push((heading.into(), ROLE_HUNK, None));
                    for row in arr.iter().take(4) {
                        let name = row[id_field].as_str().unwrap_or("unknown");
                        let tpm = row["tokens_per_min"].as_f64().unwrap_or(0.0);
                        let tot = row["total_tokens"].as_i64().unwrap_or(0);
                        let age = row["sample_age_ms"]
                            .as_i64()
                            .map(|ms| format!("{}s ago", ms / 1000))
                            .unwrap_or_else(|| "n/a".into());
                        out.push((
                            clip(
                                &format!("    {name:<18} {tpm:>8.1} tok/min ({tot} tok, {age})"),
                                width,
                            ),
                            ROLE_NORMAL,
                            None,
                        ));
                    }
                }
            }
        } else {
            let tots = self.status.get("agent_totals").unwrap_or(&Value::Null);
            out.push((
                clip(&format!("  Aggregate tokens: {tots}"), width),
                ROLE_NORMAL,
                None,
            ));
        }

        // Reporter coverage (separate from billed usage).
        let cov = &burn["reporter_coverage"];
        if cov.is_object() {
            let tot = cov["active_runs_total"].as_i64().unwrap_or(0);
            let rep = cov["active_runs_reporting"].as_i64().unwrap_or(0);
            let complete = cov["coverage_complete"].as_bool().unwrap_or(true);
            out.push((
                format!(
                    "Reporter coverage: {rep}/{tot} active runs reporting ({})",
                    if complete {
                        "complete"
                    } else {
                        "incomplete — missing reporters"
                    }
                ),
                if complete { ROLE_OK } else { ROLE_WARN },
                None,
            ));
        }

        // Shared provider quota pools (strictly separate from billed tokens!).
        out.push((
            "Shared Provider Quota Pools (window % & reset epochs):".into(),
            ROLE_ACCENT,
            None,
        ));
        if let Some(pools) = burn["quota_pools"].as_array().filter(|a| !a.is_empty()) {
            for p in pools.iter().take(6) {
                let name = p["quota_pool"].as_str().unwrap_or("pool");
                let pct_str = p["remaining_pct"]
                    .as_f64()
                    .map(|v| format!("{v:.1}% rem"))
                    .or_else(|| {
                        p["remaining_units"]
                            .as_i64()
                            .map(|u| format!("{u} units rem"))
                    })
                    .unwrap_or_else(|| "unknown".into());
                let burn_hr = p["burn_pct_per_hour"]
                    .as_f64()
                    .map(|b| format!("{b:.1} %pt/hr"))
                    .unwrap_or_else(|| "budget-only (1 sample)".into());
                out.push((
                    clip(&format!("  {name:<18} {pct_str} · {burn_hr}"), width),
                    if p["exhausted"] == true {
                        ROLE_WARN
                    } else {
                        ROLE_NORMAL
                    },
                    None,
                ));
            }
        } else {
            out.push((
                "  No provider quota-pool window observations yet.".into(),
                ROLE_DIM,
                None,
            ));
        }

        // Context occupancy gauges (strictly separate from lifetime billed usage!).
        if let Some(ctxs) = burn["context_occupancy"]
            .as_array()
            .filter(|a| !a.is_empty())
        {
            out.push((
                "Context Window Occupancy (session gauge, not billed total):".into(),
                ROLE_ACCENT,
                None,
            ));
            for c in ctxs.iter().take(4) {
                let ag = c["agent"].as_str().unwrap_or("run");
                let used = c["context_used"].as_i64().unwrap_or(0);
                let size = c["context_size"].as_i64().unwrap_or(0);
                let pct = c["occupancy_pct"]
                    .as_f64()
                    .map(|p| format!("{p:.1}%"))
                    .unwrap_or_else(|| "?".into());
                out.push((
                    clip(&format!("  {ag:<18} {used}/{size} ({pct})"), width),
                    ROLE_NORMAL,
                    None,
                ));
            }
        }

        // Selected assignment attempts & routing rationale (`BM-<issue_id>`).
        let runs = self.runs_cache.get(&issue_id).cloned().unwrap_or_default();
        if !runs.is_empty() {
            out.push((
                format!("BM-{issue_id} Attempt Attribution & Rationale:"),
                ROLE_ACCENT,
                None,
            ));
            for r in runs.iter().rev().take(4) {
                let ag = r["agent"].as_str().unwrap_or("agent");
                let model = r["resolved_model"].as_str().unwrap_or("unknown-model");
                let eff = r["reasoning_effort"].as_str().unwrap_or("unknown-effort");
                out.push((
                    clip(
                        &format!(
                            "  Run #{} · {} · model={} · effort={}",
                            r["run"].as_i64().unwrap_or(0),
                            ag,
                            model,
                            eff
                        ),
                        width,
                    ),
                    ROLE_HUNK,
                    None,
                ));
                if let Some(rat) = r["selection_rationale"].as_str().filter(|s| !s.is_empty()) {
                    out.push((clip(&format!("    why: {rat}"), width), ROLE_DIM, None));
                }
            }
        }
        out.push((
            "Missing per-run usage or model means unknown (not free).".into(),
            ROLE_DIM,
            None,
        ));
    }
}
