//! Typed `todo.attribute`, `todo.performance`, `todo.observe_usage`, `todo.burn`,
//! and `todo.route` API handlers for `P1` (`#203`), `P2` (`#204`), and `P3` (`#205`).
use super::*;
use std::collections::BTreeMap;

pub(super) fn handle_attribute(r: &Runner<'_>, path: &Path, x: &Value) -> Result<Value> {
    let actor = r.participant()?;
    let j = open(path, true)?;
    let issue = x["issue_id"]
        .as_i64()
        .or_else(|| x["id"].as_i64())
        .ok_or_else(|| invalid("Supply issue_id."))?;
    let inp = attribution::AttemptRecordInput {
        attempt_id: x["attempt_id"].as_i64(),
        issue,
        run: x["run"].as_i64(),
        external_key: x["external_key"].as_str().map(str::to_string),
        persona_selector: x["persona"]
            .as_str()
            .or_else(|| x["persona_id"].as_str())
            .or_else(|| actor["persona_id"].as_str())
            .map(str::to_string),
        role: x["role"].as_str().map(str::to_string),
        harness: x["harness"].as_str().map(str::to_string),
        provider: x["provider"].as_str().map(str::to_string),
        resolved_model: x["resolved_model"]
            .as_str()
            .or_else(|| x["model"].as_str())
            .map(str::to_string),
        model_version: x["model_version"].as_str().map(str::to_string),
        reasoning_effort: x["reasoning_effort"].as_str().map(str::to_string),
        task_family: x["task_family"].as_str().map(str::to_string),
        complexity: x["complexity"].as_str().map(str::to_string),
        track: x["track"].as_str().map(str::to_string),
        language: x["language"].as_str().map(str::to_string),
        attempt_kind: x["attempt_kind"].as_str().map(str::to_string),
        metrics: x.get("metrics").cloned(),
        started_ms: x["started_ms"].as_i64(),
        finished_ms: x["finished_ms"].as_i64(),
        retries: x["retries"].as_i64(),
        review_findings: x["review_findings"].as_i64(),
        rework_count: x["rework_count"].as_i64(),
        outcome: x["outcome"].as_str().map(str::to_string),
        selection_rationale: x["selection_rationale"].as_str().map(str::to_string),
        escalated_from: x["escalated_from"].as_str().map(str::to_string),
        operator_override: x["operator_override"].as_bool(),
    };
    let attempt_id =
        j.transaction(|| attribution::upsert_attempt(&j, Some(&r.config.store_dir), &inp))?;
    Ok(json!({
        "attempt_id": attempt_id,
        "issue_id": issue,
    }))
}

pub(super) fn handle_performance(
    r: &Runner<'_>,
    path: &Path,
    proj_opt: Option<&Project>,
    x: &Value,
) -> Result<Value> {
    let j = open(path, false)?;
    let pid = proj_opt.map(|p| auto_replicate::derive_project_id(&p.root));
    attribution_queries::query_performance(&j, Some(&r.config.store_dir), pid.as_deref(), x)
}

pub(super) fn handle_observe_usage(r: &Runner<'_>, path: &Path, x: &Value) -> Result<Value> {
    let actor = r.participant()?;
    let j = open(path, true)?;
    let obs = burn::UsageObservation {
        counter_key: x["counter_key"].as_str().map(str::to_string),
        counter_id: x["counter_id"].as_str().map(str::to_string),
        run: x["run"].as_i64(),
        issue: x["issue_id"].as_i64().or_else(|| x["id"].as_i64()),
        session_id: x["session_id"].as_str().map(str::to_string),
        persona_id: x["persona_id"]
            .as_str()
            .or_else(|| x["persona"].as_str())
            .or_else(|| actor["persona_id"].as_str())
            .map(str::to_string),
        harness: x["harness"].as_str().map(str::to_string),
        provider: x["provider"].as_str().map(str::to_string),
        model: x["model"]
            .as_str()
            .or_else(|| x["resolved_model"].as_str())
            .map(str::to_string),
        model_version: x["model_version"].as_str().map(str::to_string),
        reasoning_effort: x["reasoning_effort"].as_str().map(str::to_string),
        quota_pool: x["quota_pool"].as_str().map(str::to_string),
        input_tokens: x["input_tokens"].as_i64(),
        output_tokens: x["output_tokens"].as_i64(),
        cached_tokens: x["cached_tokens"].as_i64(),
        reasoning_tokens: x["reasoning_tokens"].as_i64(),
        total_tokens: x["total_tokens"].as_i64(),
        context_used: x["context_used"].as_i64(),
        context_size: x["context_size"].as_i64(),
        remaining_pct: x["remaining_pct"].as_f64(),
        remaining_units: x["remaining_units"]
            .as_i64()
            .or_else(|| x["remaining"].as_i64()),
        limit_units: x["limit_units"]
            .as_i64()
            .or_else(|| x["quota_limit"].as_i64()),
        reset_at_ms: x["reset_at_ms"].as_i64(),
        exhausted: x["exhausted"].as_bool(),
        ts_ms: x["ts_ms"].as_i64(),
        has_start_baseline: x["has_start_baseline"].as_bool(),
        completion_only: x["completion_only"].as_bool().unwrap_or(false),
        explicit_reset: x["explicit_reset"].as_bool().unwrap_or(false),
    };
    let receipt =
        j.transaction(|| burn::ingest_observation(&j, Some(&r.config.store_dir), &obs))?;
    serde_json::to_value(receipt).map_err(|_| invalid("Cannot serialize ingest receipt."))
}

pub(super) fn handle_burn(
    r: &Runner<'_>,
    path: &Path,
    proj_opt: Option<&Project>,
    x: &Value,
) -> Result<Value> {
    let j = open(path, false)?;
    let configured_pool = proj_opt
        .and_then(|p| workflow::load(&p.root, &workflow::cwd(r, p), &json!({})).ok())
        .map(|f| f.pool)
        .unwrap_or_default();
    burn_rollup::compute_burn_report(
        &j,
        &configured_pool,
        x["window_sec"].as_i64(),
        x["now_ms"].as_i64(),
    )
}

pub(super) fn handle_route(
    r: &Runner<'_>,
    path: &Path,
    proj_opt: Option<&Project>,
    x: &Value,
) -> Result<Value> {
    let issue_id = x["issue_id"]
        .as_i64()
        .or_else(|| x["id"].as_i64())
        .ok_or_else(|| invalid("Supply issue_id."))?;
    let actor = r.participant()?;
    let human = r.issue_reviewer(&actor);
    let inline_ov = routing::TicketRoutingOverride {
        override_agent: x["override_agent"].as_str().map(str::to_string),
        override_provider: x["override_provider"].as_str().map(str::to_string),
        override_model: x["override_model"].as_str().map(str::to_string),
        override_reasoning_effort: x["override_reasoning_effort"].as_str().map(str::to_string),
        override_persona: x["override_persona"].as_str().map(str::to_string),
        note: x["note"].as_str().map(str::to_string),
    };
    let apply =
        x["apply"].as_bool().unwrap_or(false) || x["clear_override"].as_bool().unwrap_or(false);
    let j = open(path, apply)?;
    if apply {
        if !human {
            let Some(sup) = supervisor_gate::ticket_supervisor_id(&j, issue_id)? else {
                return Err(Reply::fail(
                    "forbidden",
                    "Only a human operator or the bound ticket supervisor may persist routing overrides.",
                    "todo.route",
                ));
            };
            if !supervisor_identity::caller_matches_supervisor(&sup, &actor) {
                return Err(Reply::fail(
                    "forbidden",
                    "Only a human operator or the bound ticket supervisor may persist routing overrides.",
                    "todo.route",
                ));
            }
        }
        let to_save = if x["clear_override"].as_bool().unwrap_or(false) {
            routing::TicketRoutingOverride::default()
        } else {
            inline_ov.clone()
        };
        let actor_id = actor["id"].as_str().unwrap_or("operator");
        j.transaction(|| routing::save_ticket_override(&j, issue_id, &to_save, actor_id))?;
    }

    let flow_opt =
        proj_opt.and_then(|p| workflow::load(&p.root, &workflow::cwd(r, p), &json!({})).ok());
    let pool_entries = flow_opt.as_ref().map(|f| f.pool.as_slice()).unwrap_or(&[]);
    let wanted_role = match x["role"].as_str().unwrap_or("worker") {
        "reviewer" | "review" => pool::HarnessRole::Reviewer,
        "orchestrator" | "supervisor_review" => pool::HarnessRole::Orchestrator,
        _ => pool::HarnessRole::Worker,
    };
    let open_subtasks: i64 =
        j.db.query_row(
            "SELECT count(*) FROM issues i JOIN todo_tickets t ON i.id=t.issue
             WHERE lower(i.state) NOT IN ('done','closed','duplicate','cancelled','canceled')",
            [],
            |row| row.get(0),
        )
        .unwrap_or(1);
    let exclude = if matches!(
        wanted_role,
        pool::HarnessRole::Reviewer | pool::HarnessRole::Orchestrator
    ) {
        let rev = j.summary(issue_id)?["revision"].as_i64().unwrap_or(0);
        review_lane::last_implementer(&j, issue_id, rev)?
    } else {
        None
    };

    let decision = routing::select_for_assignment(
        pool_entries,
        &j,
        Some(&r.config.store_dir),
        issue_id,
        wanted_role,
        &BTreeMap::new(),
        &BTreeMap::new(),
        None,
        exclude.as_deref(),
        open_subtasks,
        true,
        (!apply && inline_ov.is_any_set()).then_some(&inline_ov),
    );
    Ok(json!({
        "issue_id": issue_id,
        "applied_override": apply,
        "stored_override": routing::load_ticket_override(&j, issue_id),
        "decision": decision,
    }))
}
