//! Attempt-scoped measurements reuse attribution and cumulative burn ingestion.
use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn record(
    j: &Journal,
    store: Option<&Path>,
    issue: i64,
    run: i64,
    started_ms: i64,
    finished_ms: Option<i64>,
    x: &Value,
) -> Result<i64> {
    let text = |key: &str| x[key].as_str().map(str::to_owned);
    let mut metrics = x.get("metrics").cloned().unwrap_or_else(|| json!({}));
    for key in ["wall_ms", "loc_added", "loc_removed"] {
        if let Some(n) = nonnegative(x, key)? {
            metrics[key] = json!(n);
        }
    }
    let previous_metrics: Option<String> =
        j.db.query_row(
            "SELECT metrics_json FROM todo_attempts WHERE run=?",
            [run],
            |r| r.get(0),
        )
        .optional()
        .map_err(failure)?
        .flatten();
    let previous_metrics: Value = previous_metrics
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if metrics.get("wall_ms").is_none() && previous_metrics.get("wall_ms").is_none() {
        if let Some(end) = finished_ms {
            metrics["wall_ms"] = json!(end.saturating_sub(started_ms));
        }
    }
    if let Some(reason) = x["recording_missing"].as_str() {
        metrics["recording_missing"] = json!(reason);
    }
    let outcome = x["review_outcome"].as_str();
    if outcome.is_some_and(|s| !matches!(s, "pass" | "rework")) {
        return Err(invalid("review_outcome must be pass or rework."));
    }
    let findings = nonnegative(x, "findings_count")?;
    let previous_reworks: i64 =
        j.db.query_row(
            "SELECT rework_count FROM todo_attempts WHERE run=?",
            [run],
            |r| r.get(0),
        )
        .optional()
        .map_err(failure)?
        .unwrap_or(0);
    let aid = attribution::upsert_attempt(
        j,
        store,
        &attribution::AttemptRecordInput {
            issue,
            run: Some(run),
            persona_selector: text("persona_id").or_else(|| text("persona")),
            harness: text("harness"),
            provider: text("provider"),
            resolved_model: text("model"),
            reasoning_effort: text("reasoning_effort"),
            role: text("role"),
            started_ms: Some(started_ms),
            finished_ms,
            metrics: Some(metrics),
            review_findings: findings,
            outcome: outcome.map(str::to_owned),
            rework_count: outcome.map(|s| previous_reworks.max(i64::from(s == "rework"))),
            track: text("track"),
            language: text("language"),
            ..Default::default()
        },
    )?;
    if let Some(name) = x["persona_name"].as_str() {
        j.db.execute(
            "UPDATE todo_attempts SET persona_name=?1 WHERE attempt_id=?2",
            params![name, aid],
        )
        .map_err(failure)?;
    }
    let supplied = [
        "input_tokens",
        "output_tokens",
        "cache_read_tokens",
        "total_tokens",
    ]
    .iter()
    .any(|k| x.get(*k).is_some());
    if supplied {
        type Counts = (Option<i64>, Option<i64>, Option<i64>, Option<i64>);
        let previous: Counts = j.db.query_row("SELECT last_input,last_output,last_cached,last_total FROM todo_counter_state WHERE counter_key=?",
            [format!("run:{run}:main")],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional().map_err(failure)?.unwrap_or_default();
        let counter = |key: &str, old: Option<i64>| -> Result<Option<i64>> {
            let next = nonnegative(x, key)?;
            if next.zip(old).is_some_and(|(n, o)| n < o) {
                return Err(invalid(
                    "Attempt totals cannot decrease; use observe_usage for a counter reset.",
                ));
            }
            Ok(next.or(old))
        };
        let input = counter("input_tokens", previous.0)?;
        let output = counter("output_tokens", previous.1)?;
        let cache = counter("cache_read_tokens", previous.2)?;
        let explicit_total = counter("total_tokens", None)?;
        let total = explicit_total
            .or_else(|| {
                input
                    .zip(output)
                    .zip(cache)
                    .and_then(|((i, o), c)| i.checked_add(o)?.checked_add(c))
            })
            .or(previous.3);
        if total.zip(previous.3).is_some_and(|(n, o)| n < o) {
            return Err(invalid(
                "Attempt totals cannot decrease; use observe_usage for a counter reset.",
            ));
        }
        let obs = burn::UsageObservation {
            counter_key: Some(format!("run:{run}:main")),
            run: Some(run),
            issue: Some(issue),
            persona_id: text("persona_id").or_else(|| text("persona")),
            harness: text("harness"),
            provider: text("provider"),
            model: text("model"),
            reasoning_effort: text("reasoning_effort"),
            input_tokens: input,
            output_tokens: output,
            cached_tokens: cache,
            total_tokens: total,
            has_start_baseline: Some(true),
            ts_ms: Some(finished_ms.unwrap_or_else(now)),
            ..Default::default()
        };
        // Explicit bind-run counts describe the attempt from zero. Independent
        // sessions never share a counter, even when the terminal process does.
        burn::ingest_observation(j, store, &obs)?;
    }
    if let Some(outcome) = outcome {
        let telemetry: Option<i64> =
            j.db.query_row(
                "SELECT telemetry_id FROM todo_bindings WHERE run=?",
                [run],
                |r| r.get(0),
            )
            .map_err(failure)?;
        let harness: Option<String> =
            j.db.query_row(
                "SELECT harness FROM todo_attempts WHERE attempt_id=?",
                [aid],
                |r| r.get(0),
            )
            .map_err(failure)?;
        let added = nonnegative(x, "loc_added")?;
        let removed = nonnegative(x, "loc_removed")?;
        let ts = finished_ms.unwrap_or_else(now);
        let id = if let Some(id) = telemetry {
            j.db.execute("UPDATE todo_telemetry SET outcome=?1,findings_count=COALESCE(?2,findings_count),loc_added=COALESCE(?3,loc_added),loc_removed=COALESCE(?4,loc_removed),
                rework_count=MAX(rework_count,?5),reviewer=COALESCE(?6,reviewer) WHERE id=?7",
                params![outcome,findings,added,removed,i64::from(outcome=="rework"),x["reviewer"].as_str(),id]).map_err(failure)?;
            id
        } else {
            j.db.execute("INSERT INTO todo_telemetry(issue,run,harness,reviewer,outcome,rework_count,findings_count,loc_added,loc_removed,recorded_ms)
                VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",params![issue,run,harness.unwrap_or_else(||"native".into()),
                    x["reviewer"].as_str(),outcome,i64::from(outcome=="rework"),findings.unwrap_or(0),added.unwrap_or(0),removed.unwrap_or(0),ts]).map_err(failure)?;
            j.db.last_insert_rowid()
        };
        j.db.execute(
            "UPDATE todo_bindings SET telemetry_id=?1 WHERE run=?2",
            params![id, run],
        )
        .map_err(failure)?;
    }
    Ok(aid)
}

fn nonnegative(x: &Value, key: &str) -> Result<Option<i64>> {
    match x.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .filter(|n| *n >= 0)
            .map(Some)
            .ok_or_else(|| invalid(&format!("{key} must be a nonnegative integer."))),
    }
}
