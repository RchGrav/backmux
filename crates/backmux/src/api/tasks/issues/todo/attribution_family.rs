//! Comparative model-within-task-family AND competing-track/language (`rust` vs
//! `blood`) quality, spend, benchmark, and maintainability aggregation (`P1`–`P3`).
use super::attribution_queries::{missing_summary, AttemptFull};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

fn median_i64(mut vals: Vec<i64>) -> Option<i64> {
    if vals.is_empty() {
        return None;
    }
    vals.sort_unstable();
    Some(vals[vals.len() / 2])
}

/// Side-by-side comparison of competing tracks/languages (e.g. `rust` vs `blood`)
/// implementing the same specification within each `task_family`.
pub(super) fn summarize_tracks_by_family(all: &[AttemptFull], min_samples: usize) -> Value {
    type TrackGroup<'a> = BTreeMap<String, Vec<&'a AttemptFull>>;
    let mut families: BTreeMap<String, TrackGroup<'_>> = BTreeMap::new();
    for a in all {
        let fam = a.task_family.clone().unwrap_or_else(|| "general".into());
        let trk = a
            .track
            .clone()
            .or_else(|| a.language.clone())
            .unwrap_or_else(|| "untracked".into());
        families
            .entry(fam)
            .or_default()
            .entry(trk)
            .or_default()
            .push(a);
    }

    let mut out_families = Vec::new();
    for (fam, track_map) in families {
        let mut tracks_out = Vec::new();
        for (trk, list) in &track_map {
            let impls: Vec<&&AttemptFull> =
                list.iter().filter(|a| a.role == "implementer").collect();
            let evaluated = impls
                .iter()
                .filter(|a| {
                    matches!(
                        a.outcome.as_str(),
                        "approved_first_pass" | "approved_after_rework" | "rework" | "failed"
                    )
                })
                .count();
            let first_pass = impls
                .iter()
                .filter(|a| a.outcome == "approved_first_pass")
                .count();
            let fp_rate = (evaluated > 0).then(|| (first_pass as f64) / (evaluated as f64));
            let defects: i64 = list.iter().map(|a| a.review_findings).sum();
            let reworks: i64 = list.iter().map(|a| a.rework_count).sum();
            let durations: Vec<i64> = list
                .iter()
                .filter_map(|a| a.finished_ms.map(|f| f.saturating_sub(a.started_ms)))
                .collect();
            let total_wall_ms: Option<i64> =
                (!durations.is_empty()).then(|| durations.iter().copied().sum());
            let tok_vals: Vec<i64> = list.iter().filter_map(|a| a.billed_tokens).collect();
            let tok_sum: Option<i64> = (!tok_vals.is_empty()).then(|| tok_vals.iter().sum());
            let coins_sum: i64 = list.iter().map(|a| a.coins_awarded).sum();
            let personas: BTreeSet<String> = list
                .iter()
                .filter_map(|a| a.persona_name.clone().or_else(|| a.persona_id.clone()))
                .collect();
            let models: BTreeSet<String> = list
                .iter()
                .map(|a| {
                    format!(
                        "{}/{}@{}",
                        a.provider.as_deref().unwrap_or("unknown"),
                        a.resolved_model.as_deref().unwrap_or("unknown"),
                        a.reasoning_effort.as_deref().unwrap_or("unknown")
                    )
                })
                .collect();
            let maint_count = list
                .iter()
                .filter(|a| {
                    a.attempt_kind.as_deref().is_some_and(|k| {
                        k.contains("maintainability") || k.contains("modification")
                    })
                })
                .count();
            let metric_entries: Vec<Value> = list
                .iter()
                .filter(|a| !a.metrics.is_null())
                .map(|a| {
                    json!({
                        "issue_id": a.issue,
                        "attempt_id": a.attempt_id,
                        "attempt_kind": a.attempt_kind,
                        "metrics": a.metrics,
                    })
                })
                .collect();

            tracks_out.push(json!({
                "track": if trk == "untracked" { Value::Null } else { json!(trk) },
                "language": list.iter().find_map(|a| a.language.clone()),
                "personas": personas.into_iter().collect::<Vec<_>>(),
                "models_used": models.into_iter().collect::<Vec<_>>(),
                "sample_size": list.len(),
                "implementer_attempts": impls.len(),
                "maintainability_modification_attempts": maint_count,
                "evaluated_implementations": evaluated,
                "first_pass_acceptances": first_pass,
                "first_pass_rate": fp_rate,
                "verified_defects": defects,
                "rework_count": reworks,
                "total_wall_duration_ms": total_wall_ms,
                "median_attempt_duration_ms": median_i64(durations),
                "billed_tokens_observed_total": tok_sum,
                "billed_tokens_observed_runs": tok_vals.len(),
                "coins_awarded": coins_sum,
                "benchmark_and_maintainability_metrics": metric_entries,
                "missing_observations": missing_summary(list),
            }));
        }
        out_families.push(json!({
            "task_family": fam,
            "min_samples_required": min_samples,
            "tracks": tracks_out,
        }));
    }

    json!({
        "by": "track",
        "min_samples_required": min_samples,
        "total_attempts": all.len(),
        "task_families": out_families,
    })
}

pub(super) fn summarize_models_by_family(all: &[AttemptFull], min_samples: usize) -> Value {
    type FamilyKey = (String, String, String);
    type ModelKey = (String, String, String);
    let mut families: BTreeMap<FamilyKey, BTreeMap<ModelKey, Vec<&AttemptFull>>> = BTreeMap::new();
    for a in all {
        let fam = a.task_family.clone().unwrap_or_else(|| "general".into());
        let prov = a.provider.clone().unwrap_or_else(|| "unknown".into());
        let model = a.resolved_model.clone().unwrap_or_else(|| "unknown".into());
        let eff = a
            .reasoning_effort
            .clone()
            .unwrap_or_else(|| "unknown".into());
        families
            .entry((
                fam,
                a.role.clone(),
                a.complexity.clone().unwrap_or_else(|| "unknown".into()),
            ))
            .or_default()
            .entry((prov, model, eff))
            .or_default()
            .push(a);
    }

    let mut family_reports = Vec::new();
    for ((fam, role, complexity), model_map) in families {
        let mut model_rows = Vec::new();
        let mut qualified: Vec<(String, f64, i64, usize)> = Vec::new();

        for ((prov, model, eff), list) in &model_map {
            let n = list.len();
            let evaluated = list
                .iter()
                .filter(|a| {
                    matches!(
                        a.outcome.as_str(),
                        "approved_first_pass"
                            | "approved_after_rework"
                            | "rework"
                            | "failed"
                            | "review_approved"
                            | "changes_requested"
                    )
                })
                .count();
            let first_pass = list
                .iter()
                .filter(|a| {
                    matches!(
                        a.outcome.as_str(),
                        "approved_first_pass" | "review_approved"
                    )
                })
                .count();
            let fp_rate = (evaluated > 0).then(|| (first_pass as f64) / (evaluated as f64));
            let defects: i64 = list.iter().map(|a| a.review_findings).sum();
            let reworks: i64 = list.iter().map(|a| a.rework_count).sum();
            let durations: Vec<i64> = list
                .iter()
                .filter_map(|a| a.finished_ms.map(|f| f.saturating_sub(a.started_ms)))
                .collect();
            let tok_vals: Vec<i64> = list.iter().filter_map(|a| a.billed_tokens).collect();
            let tok_sum: Option<i64> = (!tok_vals.is_empty()).then(|| tok_vals.iter().sum());
            let coins_sum: i64 = list.iter().map(|a| a.coins_awarded).sum();
            let personas: BTreeSet<String> = list
                .iter()
                .filter_map(|a| a.persona_id.clone().or_else(|| a.persona_name.clone()))
                .collect();
            let tracks: BTreeSet<String> = list
                .iter()
                .filter_map(|a| a.track.clone().or_else(|| a.language.clone()))
                .collect();
            let high_complexity = list
                .iter()
                .filter(|a| a.complexity.as_deref() == Some("high"))
                .count();

            let label = format!("{prov}/{model}@{eff}");
            if model != "unknown" && evaluated >= min_samples {
                if let Some(rate) = fp_rate {
                    qualified.push((label, rate, reworks, evaluated));
                }
            }

            model_rows.push(json!({
                "provider": if prov == "unknown" { Value::Null } else { json!(prov) },
                "resolved_model": if model == "unknown" { Value::Null } else { json!(model) },
                "reasoning_effort": if eff == "unknown" { Value::Null } else { json!(eff) },
                "sample_size": n,
                "evaluated_outcomes": evaluated,
                "distinct_personas": personas.into_iter().collect::<Vec<_>>(),
                "tracks": tracks.into_iter().collect::<Vec<_>>(),
                "high_complexity_attempts": high_complexity,
                "first_pass_acceptances": first_pass,
                "first_pass_rate": fp_rate,
                "verified_defects": defects,
                "rework_count": reworks,
                "median_duration_ms": median_i64(durations),
                "billed_tokens_observed_total": tok_sum,
                "billed_tokens_observed_runs": tok_vals.len(),
                "coins_awarded": coins_sum,
                "missing_observations": missing_summary(list),
            }));
        }

        let (winner, winner_reason) = if qualified.len() < 2 {
            (
                "undetermined".to_string(),
                format!(
                    "insufficient_sample_size: need >= 2 models with >= {min_samples} evaluated attempts in this task family"
                ),
            )
        } else {
            qualified.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| b.3.cmp(&a.3))
            });
            if (qualified[0].1 - qualified[1].1).abs() < 0.05 && qualified[0].2 == qualified[1].2 {
                (
                    "undetermined".to_string(),
                    "statistical_tie: top models are within 5% first-pass acceptance".into(),
                )
            } else {
                (
                    qualified[0].0.clone(),
                    format!(
                        "highest first-pass acceptance ({:.0}%) with lowest rework across n={} comparable tasks",
                        qualified[0].1 * 100.0,
                        qualified[0].3
                    ),
                )
            }
        };

        family_reports.push(json!({
            "task_family": fam,
            "role": role,
            "complexity": complexity,
            "min_samples_required": min_samples,
            "winner": winner,
            "winner_reason": winner_reason,
            "unit_separation_note": "Percentage points, raw token counts, and coin awards are reported in separate native units and never equated.",
            "models": model_rows,
        }));
    }

    json!({
        "by": "model",
        "min_samples_required": min_samples,
        "total_attempts": all.len(),
        "task_families": family_reports,
    })
}
