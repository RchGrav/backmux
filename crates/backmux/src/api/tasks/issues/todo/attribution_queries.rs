//! Multi-angle `P1` & `P3` performance queries (`by: "persona" | "model" | "assignment"`),
//! returning-persona reusable context, and distinct implementer vs reviewer credit (`#203` / `#205`).
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const DEFAULT_MIN_SAMPLES_FOR_WINNER: usize = 5;

#[derive(Clone, Debug)]
pub(super) struct AttemptFull {
    pub attempt_id: i64,
    pub issue: i64,
    pub run: Option<i64>,
    pub persona_id: Option<String>,
    pub persona_name: Option<String>,
    pub role: String,
    pub harness: Option<String>,
    pub provider: Option<String>,
    pub resolved_model: Option<String>,
    pub model_version: Option<String>,
    pub reasoning_effort: Option<String>,
    pub task_family: Option<String>,
    pub complexity: Option<String>,
    pub track: Option<String>,
    pub language: Option<String>,
    pub attempt_kind: Option<String>,
    pub metrics: Value,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    pub retries: i64,
    pub review_findings: i64,
    pub rework_count: i64,
    pub outcome: String,
    pub selection_rationale: Option<String>,
    pub escalated_from: Option<String>,
    pub operator_override: bool,
    pub supervisor_id: Option<String>,
    pub intervals: Vec<Value>,
    pub billed_tokens: Option<i64>,
    pub coins_awarded: i64,
    pub coin_events: Vec<Value>,
}

fn load_attempts(
    j: &Journal,
    issue_filter: Option<i64>,
    family_filter: Option<&str>,
    role_filter: Option<&str>,
    track_filter: Option<&str>,
) -> Result<Vec<AttemptFull>> {
    let mut stmt =
        j.db.prepare(
            "SELECT a.attempt_id, a.issue, a.run, a.persona_id, a.persona_name, a.role,
                    a.harness, a.provider, a.resolved_model, a.model_version, a.reasoning_effort,
                    a.task_family, a.complexity, a.started_ms, a.finished_ms, a.retries,
                    a.review_findings, a.rework_count, a.outcome, a.selection_rationale,
                    a.escalated_from, a.operator_override, a.supervisor_id,
                    (SELECT u.total FROM todo_usage u WHERE u.run = a.run),
                    a.track, a.language, a.attempt_kind, a.metrics_json
             FROM todo_attempts a
             WHERE (?1 IS NULL OR a.issue = ?1)
               AND (?2 IS NULL OR lower(COALESCE(a.task_family,'')) = lower(?2))
               AND (?3 IS NULL OR lower(a.role) = lower(?3))
               AND (?4 IS NULL OR lower(COALESCE(a.track, a.language, '')) = lower(?4))
             ORDER BY a.attempt_id ASC",
        )
        .map_err(failure)?;
    let base_rows = stmt
        .query_map(
            params![issue_filter, family_filter, role_filter, track_filter],
            |r| {
                let m_raw: Option<String> = r.get(27)?;
                let metrics = m_raw
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or(Value::Null);
                Ok(AttemptFull {
                    attempt_id: r.get(0)?,
                    issue: r.get(1)?,
                    run: r.get(2)?,
                    persona_id: r.get(3)?,
                    persona_name: r.get(4)?,
                    role: r.get(5)?,
                    harness: r.get(6)?,
                    provider: r.get(7)?,
                    resolved_model: r.get(8)?,
                    model_version: r.get(9)?,
                    reasoning_effort: r.get(10)?,
                    task_family: r.get(11)?,
                    complexity: r.get(12)?,
                    track: r.get(24)?,
                    language: r.get(25)?,
                    attempt_kind: r.get(26)?,
                    metrics,
                    started_ms: r.get(13)?,
                    finished_ms: r.get(14)?,
                    retries: r.get(15)?,
                    review_findings: r.get(16)?,
                    rework_count: r.get(17)?,
                    outcome: r.get(18)?,
                    selection_rationale: r.get(19)?,
                    escalated_from: r.get(20)?,
                    operator_override: r.get::<_, i64>(21)? != 0,
                    supervisor_id: r.get(22)?,
                    intervals: Vec::new(),
                    billed_tokens: r.get(23)?,
                    coins_awarded: 0,
                    coin_events: Vec::new(),
                })
            },
        )
        .map_err(failure)?;

    let mut out = Vec::new();
    for item in base_rows {
        let mut a = item.map_err(failure)?;
        if a.billed_tokens.is_none() {
            let query_res = if let Some(r) = a.run {
                j.db.query_row(
                    "SELECT SUM(last_total) FROM todo_counter_state WHERE run=?1 AND last_total IS NOT NULL",
                    [r],
                    |row| row.get::<_, Option<i64>>(0),
                )
            } else {
                Ok(None)
            };
            a.billed_tokens = query_res.ok().flatten();
        }
        let mut m_stmt = j
            .db
            .prepare(
                "SELECT seq,provider,resolved_model,model_version,reasoning_effort,started_ms,ended_ms
                 FROM todo_attempt_models WHERE attempt_id=?1 ORDER BY seq ASC",
            )
            .map_err(failure)?;
        a.intervals = m_stmt
            .query_map([a.attempt_id], |r| {
                Ok(json!({
                    "seq": r.get::<_, i64>(0)?,
                    "provider": r.get::<_, Option<String>>(1)?,
                    "resolved_model": r.get::<_, Option<String>>(2)?,
                    "model_version": r.get::<_, Option<String>>(3)?,
                    "reasoning_effort": r.get::<_, Option<String>>(4)?,
                    "started_ms": r.get::<_, i64>(5)?,
                    "ended_ms": r.get::<_, Option<i64>>(6)?,
                }))
            })
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;

        let mut c_stmt =
            j.db.prepare(
                "SELECT tx_key,coins,award_kind,reason,supervisor_id,event_seq,recorded_ms
                 FROM todo_attempt_coins
                 WHERE attempt_id=?1
                    OR (attempt_id IS NULL AND issue=?2 AND role=?3 AND persona_id=COALESCE(?4,''))
                 ORDER BY recorded_ms ASC",
            )
            .map_err(failure)?;
        let cevs = c_stmt
            .query_map(params![a.attempt_id, a.issue, a.role, a.persona_id], |r| {
                let c: i64 = r.get(1)?;
                Ok((
                    c,
                    json!({
                        "tx_key": r.get::<_, String>(0)?,
                        "coins": c,
                        "award_kind": r.get::<_, String>(2)?,
                        "reason": r.get::<_, String>(3)?,
                        "supervisor_id": r.get::<_, Option<String>>(4)?,
                        "event_seq": r.get::<_, Option<i64>>(5)?,
                        "recorded_ms": r.get::<_, i64>(6)?,
                    }),
                ))
            })
            .map_err(failure)?;
        for cev in cevs {
            let (c, val) = cev.map_err(failure)?;
            a.coins_awarded = a.coins_awarded.saturating_add(c);
            a.coin_events.push(val);
        }
        out.push(a);
    }
    Ok(out)
}

fn attempt_to_json(a: &AttemptFull) -> Value {
    json!({
        "attempt_id": a.attempt_id,
        "issue_id": a.issue,
        "run": a.run,
        "persona_id": a.persona_id,
        "persona_name": a.persona_name,
        "role": a.role,
        "harness": a.harness,
        "provider": a.provider,
        "resolved_model": a.resolved_model,
        "model_version": a.model_version,
        "reasoning_effort": a.reasoning_effort,
        "task_family": a.task_family,
        "complexity": a.complexity,
        "track": a.track,
        "language": a.language,
        "attempt_kind": a.attempt_kind,
        "metrics": a.metrics,
        "started_ms": a.started_ms,
        "finished_ms": a.finished_ms,
        "duration_ms": a.finished_ms.map(|f| f.saturating_sub(a.started_ms)),
        "retries": a.retries,
        "review_findings": a.review_findings,
        "rework_count": a.rework_count,
        "outcome": a.outcome,
        "selection_rationale": a.selection_rationale,
        "escalated_from": a.escalated_from,
        "operator_override": a.operator_override,
        "supervisor_id": a.supervisor_id,
        "model_intervals": a.intervals,
        "billed_tokens": a.billed_tokens,
        "coins_awarded": a.coins_awarded,
        "coin_events": a.coin_events,
    })
}

pub(super) fn missing_summary(items: &[&AttemptFull]) -> Value {
    json!({
        "persona_id": items.iter().filter(|a| a.persona_id.is_none()).count(),
        "provider": items.iter().filter(|a| a.provider.is_none()).count(),
        "resolved_model": items.iter().filter(|a| a.resolved_model.is_none()).count(),
        "model_version": items.iter().filter(|a| a.model_version.is_none()).count(),
        "reasoning_effort": items.iter().filter(|a| a.reasoning_effort.is_none()).count(),
        "duration_ms": items.iter().filter(|a| a.finished_ms.is_none()).count(),
        "billed_tokens": items.iter().filter(|a| a.billed_tokens.is_none()).count(),
    })
}

pub(super) fn reusable_persona_context(
    store_dir: Option<&Path>,
    persona_selector: &str,
    current_project_id: Option<&str>,
) -> Value {
    #[cfg(feature = "ai")]
    if let Some(sdir) = store_dir.filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(Some(ps)) = crate::personas::store::PersonaStore::open_readonly(sdir) {
            if let Ok(Some(acct)) = ps.resolve(persona_selector) {
                let accs = ps
                    .accomplishments_for(&acct.persona_id, 20)
                    .unwrap_or_default();
                let notes = ps
                    .read_project_notes(&acct.persona_id, current_project_id)
                    .unwrap_or_default();
                let ws = crate::personas::perks::existing_personal_workspace(sdir, &acct)
                    .map(|p| p.to_string_lossy().into_owned());
                return json!({
                    "persona_id": acct.persona_id,
                    "display_name": acct.display_name,
                    "total_coins": acct.total_coins,
                    "evaluated_tickets": acct.evaluated_tickets,
                    "last_review_score": acct.last_review_score,
                    "reincarnations": acct.reincarnations,
                    "global_accomplishments": accs,
                    "project_scoped_notes": notes,
                    "current_project_id": current_project_id,
                    "personal_workspace": ws,
                });
            }
        }
    }
    json!({
        "persona_id": Value::Null,
        "display_name": persona_selector,
        "global_accomplishments": [],
        "project_scoped_notes": [],
        "current_project_id": current_project_id,
        "personal_workspace": Value::Null,
    })
}

pub(super) fn query_performance(
    j: &Journal,
    store_dir: Option<&Path>,
    current_project_id: Option<&str>,
    x: &Value,
) -> Result<Value> {
    let by = x["by"].as_str().unwrap_or("model");
    let min_samples = x["min_samples"]
        .as_u64()
        .map(|n| n.max(1) as usize)
        .unwrap_or(DEFAULT_MIN_SAMPLES_FOR_WINNER);
    let issue_filter = x["issue_id"].as_i64().or_else(|| x["id"].as_i64());
    let family_filter = x["task_family"].as_str().filter(|s| !s.trim().is_empty());
    let role_filter = x["role"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(attribution::normalize_attempt_role);
    let persona_filter = x["persona"]
        .as_str()
        .or_else(|| x["target"].as_str())
        .filter(|s| !s.trim().is_empty());
    let track_filter = x["track"]
        .as_str()
        .or_else(|| x["language"].as_str())
        .filter(|s| !s.trim().is_empty());

    let all = load_attempts(j, issue_filter, family_filter, role_filter, track_filter)?;

    match by {
        "track" => Ok(attribution_family::summarize_tracks_by_family(
            &all,
            min_samples,
        )),
        "persona" => {
            let wanted_pid = persona_filter.and_then(|sel| {
                let (pid, pname) =
                    attribution::resolve_persona_identity_readonly(store_dir, Some(sel));
                pid.or(pname)
            });
            let mut groups: BTreeMap<String, Vec<&AttemptFull>> = BTreeMap::new();
            for a in &all {
                let key = a
                    .persona_id
                    .clone()
                    .or_else(|| a.persona_name.clone())
                    .unwrap_or_else(|| "unattributed".into());
                if let Some(ref w) = wanted_pid {
                    let matches = a.persona_id.as_deref() == Some(w.as_str())
                        || a.persona_name
                            .as_deref()
                            .is_some_and(|n| n.eq_ignore_ascii_case(w))
                        || key.eq_ignore_ascii_case(w);
                    if !matches {
                        continue;
                    }
                }
                groups.entry(key).or_default().push(a);
            }
            if groups.is_empty() {
                if let Some(sel) = persona_filter {
                    let ctx = reusable_persona_context(store_dir, sel, current_project_id);
                    return Ok(json!({
                        "by": "persona",
                        "personas": [{
                            "persona_key": ctx["persona_id"].as_str().unwrap_or(sel),
                            "reusable_context": ctx,
                            "sample_size": 0,
                            "implementer_attempts": 0,
                            "reviewer_attempts": 0,
                            "models_used": [],
                            "providers_used": [],
                            "coins_awarded_in_project": 0,
                            "coin_events": [],
                            "missing_observations": missing_summary(&[]),
                            "attempts": [],
                        }],
                    }));
                }
            }
            let mut personas_out = Vec::new();
            for (pkey, list) in groups {
                let mut models = BTreeSet::new();
                let mut providers = BTreeSet::new();
                let (mut impl_cnt, mut rev_cnt, mut first_pass) = (0usize, 0usize, 0usize);
                let (mut findings_rep, mut rework_rec, mut coins_sum) = (0i64, 0i64, 0i64);
                let mut coin_events = Vec::new();
                for a in &list {
                    if a.role == "reviewer" {
                        rev_cnt += 1;
                        findings_rep += a.review_findings;
                    } else if a.role == "implementer" {
                        impl_cnt += 1;
                        rework_rec += a.rework_count;
                        if a.outcome == "approved_first_pass" {
                            first_pass += 1;
                        }
                    }
                    if let Some(ref m) = a.resolved_model {
                        models.insert(m.clone());
                    }
                    if let Some(ref p) = a.provider {
                        providers.insert(p.clone());
                    }
                    for iv in &a.intervals {
                        if let Some(m) = iv["resolved_model"].as_str() {
                            models.insert(m.to_string());
                        }
                        if let Some(p) = iv["provider"].as_str() {
                            providers.insert(p.to_string());
                        }
                    }
                    coins_sum = coins_sum.saturating_add(a.coins_awarded);
                    coin_events.extend(a.coin_events.iter().cloned());
                }
                let ctx = reusable_persona_context(store_dir, &pkey, current_project_id);
                personas_out.push(json!({
                    "persona_key": pkey,
                    "persona_id": list.iter().find_map(|a| a.persona_id.clone()).or_else(|| ctx["persona_id"].as_str().map(str::to_string)),
                    "persona_name": list.iter().find_map(|a| a.persona_name.clone()).or_else(|| ctx["display_name"].as_str().map(str::to_string)),
                    "reusable_context": ctx,
                    "sample_size": list.len(),
                    "implementer_attempts": impl_cnt,
                    "reviewer_attempts": rev_cnt,
                    "first_pass_acceptances": first_pass,
                    "rework_received": rework_rec,
                    "review_findings_reported": findings_rep,
                    "models_used": models.into_iter().collect::<Vec<_>>(),
                    "providers_used": providers.into_iter().collect::<Vec<_>>(),
                    "coins_awarded_in_project": coins_sum,
                    "coin_events": coin_events,
                    "missing_observations": missing_summary(&list),
                    "attempts": list.iter().map(|a| attempt_to_json(a)).collect::<Vec<_>>(),
                }));
            }
            Ok(json!({ "by": "persona", "sample_size": all.len(), "personas": personas_out }))
        }
        "assignment" => {
            let mut by_issue: BTreeMap<i64, Vec<&AttemptFull>> = BTreeMap::new();
            for a in &all {
                by_issue.entry(a.issue).or_default().push(a);
            }
            let mut assignments = Vec::new();
            for (iid, list) in by_issue {
                let summary = j.summary(iid).unwrap_or_else(|_| json!({"id": iid}));
                let mut coin_stmt = j
                    .db
                    .prepare(
                        "SELECT tx_key,attempt_id,persona_id,persona_name,role,coins,award_kind,reason,supervisor_id,recorded_ms
                         FROM todo_attempt_coins WHERE issue=?1 ORDER BY recorded_ms ASC",
                    )
                    .map_err(failure)?;
                let all_coins = coin_stmt
                    .query_map([iid], |r| {
                        Ok(json!({
                            "tx_key": r.get::<_, String>(0)?,
                            "attempt_id": r.get::<_, Option<i64>>(1)?,
                            "persona_id": r.get::<_, String>(2)?,
                            "persona_name": r.get::<_, Option<String>>(3)?,
                            "role": r.get::<_, String>(4)?,
                            "coins": r.get::<_, i64>(5)?,
                            "award_kind": r.get::<_, String>(6)?,
                            "reason": r.get::<_, String>(7)?,
                            "supervisor_id": r.get::<_, Option<String>>(8)?,
                            "recorded_ms": r.get::<_, i64>(9)?,
                        }))
                    })
                    .map_err(failure)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(failure)?;

                assignments.push(json!({
                    "issue_id": iid,
                    "title": summary["title"],
                    "state": summary["state"],
                    "sample_size": list.len(),
                    "implementer_contributions": list.iter().filter(|a| a.role == "implementer").map(|a| attempt_to_json(a)).collect::<Vec<_>>(),
                    "reviewer_contributions": list.iter().filter(|a| a.role == "reviewer").map(|a| attempt_to_json(a)).collect::<Vec<_>>(),
                    "attempts": list.iter().map(|a| attempt_to_json(a)).collect::<Vec<_>>(),
                    "coin_events": all_coins,
                    "missing_observations": missing_summary(&list),
                }));
            }
            Ok(json!({ "by": "assignment", "sample_size": all.len(), "assignments": assignments }))
        }
        _ => Ok(attribution_family::summarize_models_by_family(
            &all,
            min_samples,
        )),
    }
}
