//! Idempotent cumulative-counter epoch differencing & quota-pool ingestion
//! engine (`P2` / `#204`).
use super::burn::{
    default_quota_pool, effective_cumulative_total, resolve_counter_key, IngestReceipt,
    UsageObservation, MAX_QUOTA_SAMPLE_ROWS, MAX_TOKEN_INCREMENT_ROWS,
};
use super::*;

#[derive(Default)]
struct ExistingCounter {
    epoch: i64,
    run: Option<i64>,
    issue: Option<i64>,
    persona_id: Option<String>,
    harness: Option<String>,
    provider: Option<String>,
    model: Option<String>,
    quota_pool: Option<String>,
    last_input: Option<i64>,
    last_output: Option<i64>,
    last_cached: Option<i64>,
    last_reasoning: Option<i64>,
    last_total: Option<i64>,
    unmeasured_baseline: i64,
    sample_count: i64,
    unmeasured_initial: bool,
    completion_only: bool,
    last_ts_ms: i64,
}

/// Difference one cumulative counter & quota observation idempotently inside `j`.
pub(super) fn ingest_observation(
    j: &Journal,
    store_dir: Option<&Path>,
    obs: &UsageObservation,
) -> Result<IngestReceipt> {
    if j.db.is_autocommit() {
        j.transaction(|| ingest_observation_inner(j, store_dir, obs))
    } else {
        ingest_observation_inner(j, store_dir, obs)
    }
}

fn ingest_observation_inner(
    j: &Journal,
    store_dir: Option<&Path>,
    obs: &UsageObservation,
) -> Result<IngestReceipt> {
    let ts_ms = obs.ts_ms.unwrap_or_else(now);
    let key = resolve_counter_key(obs);

    let mut run_id = obs.run;
    let mut issue_id = obs.issue;
    let mut harness = obs.harness.clone();
    let mut persona_id = obs.persona_id.clone();
    let mut run_finished = false;

    if let Some(r) = run_id {
        if let Ok(Some((iss, ag, status, exec_opt, finished_ms))) =
            j.db.query_row(
                "SELECT issue, agent, status, execution, finished_ms FROM todo_runs WHERE run=?1",
                [r],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                    ))
                },
            )
            .optional()
        {
            run_finished =
                status != "running" && finished_ms.is_none_or(|finished| ts_ms >= finished);
            if issue_id.is_none() {
                issue_id = Some(iss);
            }
            if harness.is_none() && !ag.is_empty() {
                harness = Some(ag);
            }
            #[cfg(feature = "ai")]
            if persona_id.is_none() {
                if let (Some(sdir), Some(exec_raw)) = (store_dir, exec_opt.as_deref()) {
                    if let Ok(ev) = serde_json::from_str::<Value>(exec_raw) {
                        if let Some(proc_id) = ev["process"].as_str() {
                            persona_id =
                                crate::personas::help_read::lookup_active_persona_id(sdir, proc_id);
                        }
                    }
                }
            }
        }
        if persona_id.is_none() {
            persona_id = j
                .db
                .query_row(
                    "SELECT persona_id FROM todo_attempts WHERE run=?1 AND persona_id IS NOT NULL LIMIT 1",
                    [r],
                    |row| row.get(0),
                )
                .optional()
                .ok()
                .flatten();
        }
    }

    // A fresh managed run supplies a real zero baseline. Adopt it when the
    // harness first identifies its stable session counter (reconnect-safe).
    if let Some(run) = run_id {
        if obs.session_id.is_some() && obs.counter_id.as_deref().unwrap_or("main") == "main" {
            j.db.execute(
                "UPDATE todo_counter_state SET counter_key=?1
                 WHERE counter_key=?2 AND sample_count=0 AND last_total=0
                   AND NOT EXISTS(SELECT 1 FROM todo_counter_state WHERE counter_key=?1)",
                params![key, format!("run:{run}:main")],
            )
            .map_err(failure)?;
        }
    }

    let existing: Option<ExistingCounter> = j
        .db
        .query_row(
            "SELECT counter_epoch,run,issue,persona_id,harness,provider,model,quota_pool,
                    last_input,last_output,last_cached,last_reasoning,last_total,
                    unmeasured_baseline_tokens,sample_count,unmeasured_initial,completion_only,last_ts_ms
             FROM todo_counter_state WHERE counter_key=?1",
            [&key],
            |r| {
                Ok(ExistingCounter {
                    epoch: r.get(0)?,
                    run: r.get(1)?,
                    issue: r.get(2)?,
                    persona_id: r.get(3)?,
                    harness: r.get(4)?,
                    provider: r.get(5)?,
                    model: r.get(6)?,
                    quota_pool: r.get(7)?,
                    last_input: r.get(8)?,
                    last_output: r.get(9)?,
                    last_cached: r.get(10)?,
                    last_reasoning: r.get(11)?,
                    last_total: r.get(12)?,
                    unmeasured_baseline: r.get(13)?,
                    sample_count: r.get(14)?,
                    unmeasured_initial: r.get::<_, i64>(15)? != 0,
                    completion_only: r.get::<_, i64>(16)? != 0,
                    last_ts_ms: r.get(17)?,
                })
            },
        )
        .optional()
        .map_err(failure)?;

    // Older observations are replayed history, not proof of a counter reset.
    // Ignoring them also prevents stale model/context metadata replacing current state.
    if let Some(prev) = existing.as_ref().filter(|prev| ts_ms < prev.last_ts_ms) {
        return Ok(IngestReceipt {
            counter_key: key,
            counter_epoch: prev.epoch,
            delta_input: 0,
            delta_output: 0,
            delta_cached: 0,
            delta_reasoning: 0,
            delta_total: 0,
            unmeasured_initial: prev.unmeasured_initial,
            completion_only: prev.completion_only,
            duplicate_ignored: true,
            quota_pool_recorded: None,
        });
    }
    if run_id.is_none() {
        run_id = existing.as_ref().and_then(|e| e.run);
    }
    if issue_id.is_none() {
        issue_id = existing.as_ref().and_then(|e| e.issue);
    }
    if persona_id.is_none() {
        persona_id = existing.as_ref().and_then(|e| e.persona_id.clone());
    }
    if obs.harness.is_none() {
        harness = existing
            .as_ref()
            .and_then(|e| e.harness.clone())
            .or(harness);
    }
    let model = obs
        .model
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| existing.as_ref().and_then(|e| e.model.clone()));
    let previous_provider = existing.as_ref().and_then(|e| e.provider.clone());
    // Preserve reported identity across partial reports; never infer it from
    // the configured harness or routing pool when only tokens were observed.
    let provider = obs
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .or_else(|| previous_provider.clone());
    let quota_pool = obs
        .quota_pool
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            (previous_provider.is_none() || provider == previous_provider)
                .then(|| existing.as_ref().and_then(|e| e.quota_pool.clone()))
                .flatten()
        })
        .or_else(|| default_quota_pool(None, provider.as_deref(), harness.as_deref()));
    let supervisor_id =
        issue_id.and_then(|iid| supervisor_gate::ticket_supervisor_id(j, iid).ok().flatten());

    let eff_total =
        effective_cumulative_total(obs.input_tokens, obs.output_tokens, obs.total_tokens);
    let has_token_payload = eff_total.is_some()
        || obs.input_tokens.is_some()
        || obs.output_tokens.is_some()
        || obs.cached_tokens.is_some()
        || obs.reasoning_tokens.is_some();

    let mut epoch = existing.as_ref().map_or(1, |e| e.epoch);
    let mut delta_in = 0i64;
    let mut delta_out = 0i64;
    let mut delta_cached = 0i64;
    let mut delta_reas = 0i64;
    let mut delta_tot = 0i64;
    let mut unmeasured_initial = existing.as_ref().is_some_and(|e| e.unmeasured_initial);
    let mut unmeasured_base = existing.as_ref().map_or(0, |e| e.unmeasured_baseline);
    let mut duplicate_ignored = false;

    if has_token_payload {
        let cur_in = obs.input_tokens.filter(|&v| v >= 0);
        let cur_out = obs.output_tokens.filter(|&v| v >= 0);
        let cur_cached = obs.cached_tokens.filter(|&v| v >= 0);
        let cur_reas = obs.reasoning_tokens.filter(|&v| v >= 0);

        let components_dropped = existing.as_ref().is_some_and(|prev| {
            cur_in
                .zip(prev.last_input)
                .is_some_and(|(cur, old)| cur < old)
                || cur_out
                    .zip(prev.last_output)
                    .is_some_and(|(cur, old)| cur < old)
        });
        let resetting = obs.explicit_reset || components_dropped;
        let cur_tot = if let Some(total) = obs.total_tokens.filter(|&v| v >= 0) {
            Some(total)
        } else if let Some(prev) = existing
            .as_ref()
            .filter(|prev| !resetting && prev.last_total.is_some())
        {
            // A reported total is authoritative even when the provider's
            // component breakdown is incomplete. Add only known changes.
            let input_change = cur_in
                .zip(prev.last_input)
                .map_or(0, |(cur, old)| cur.saturating_sub(old));
            let output_change = cur_out
                .zip(prev.last_output)
                .map_or(0, |(cur, old)| cur.saturating_sub(old));
            prev.last_total.map(|total| {
                total
                    .saturating_add(input_change)
                    .saturating_add(output_change)
            })
        } else if cur_in.is_some() || cur_out.is_some() {
            effective_cumulative_total(
                cur_in.or_else(|| {
                    (!resetting)
                        .then(|| existing.as_ref().and_then(|e| e.last_input))
                        .flatten()
                }),
                cur_out.or_else(|| {
                    (!resetting)
                        .then(|| existing.as_ref().and_then(|e| e.last_output))
                        .flatten()
                }),
                None,
            )
        } else {
            existing.as_ref().and_then(|e| e.last_total)
        };
        let same_payload = existing.as_ref().is_some_and(|prev| {
            prev.last_total == cur_tot
                && (cur_in.is_none() || cur_in == prev.last_input)
                && (cur_out.is_none() || cur_out == prev.last_output)
                && (cur_cached.is_none() || cur_cached == prev.last_cached)
                && (cur_reas.is_none() || cur_reas == prev.last_reasoning)
        });
        let replayed_reset = obs.explicit_reset
            && same_payload
            && existing
                .as_ref()
                .is_some_and(|prev| ts_ms == prev.last_ts_ms);
        let counter_dropped = !replayed_reset
            && existing.as_ref().is_some_and(|prev| {
                resetting
                    || cur_tot
                        .zip(prev.last_total)
                        .is_some_and(|(cur, old)| cur < old)
            });
        let has_baseline = obs.has_start_baseline.unwrap_or(false);
        let total = cur_tot.unwrap_or(0);

        if counter_dropped {
            epoch += 1;
            if total > 0 && !obs.has_start_baseline.unwrap_or(false) {
                unmeasured_initial = true;
                unmeasured_base = unmeasured_base.saturating_add(total);
            } else {
                unmeasured_initial = false;
                delta_in = cur_in.unwrap_or(0);
                delta_out = cur_out.unwrap_or(0);
                delta_cached = cur_cached.unwrap_or(0);
                delta_reas = cur_reas.unwrap_or(0);
                delta_tot = total;
            }
        } else if let Some(prev) = existing.as_ref().filter(|prev| prev.last_total.is_some()) {
            let prev_tot = prev.last_total.unwrap_or(0);
            let same_tot = prev.last_total == cur_tot;
            let same_sub = (cur_in.is_none() || cur_in == prev.last_input)
                && (cur_out.is_none() || cur_out == prev.last_output)
                && (cur_cached.is_none() || cur_cached == prev.last_cached)
                && (cur_reas.is_none() || cur_reas == prev.last_reasoning);
            if same_tot && same_sub && prev.sample_count > 0 {
                duplicate_ignored = true;
            } else {
                delta_tot = total.saturating_sub(prev_tot).max(0);
                delta_in = cur_in
                    .map(|v| (v - prev.last_input.unwrap_or(0)).max(0))
                    .unwrap_or(0);
                delta_out = cur_out
                    .map(|v| (v - prev.last_output.unwrap_or(0)).max(0))
                    .unwrap_or(0);
                delta_cached = cur_cached
                    .map(|v| (v - prev.last_cached.unwrap_or(0)).max(0))
                    .unwrap_or(0);
                delta_reas = cur_reas
                    .map(|v| (v - prev.last_reasoning.unwrap_or(0)).max(0))
                    .unwrap_or(0);
            }
        } else if total == 0 || has_baseline {
            delta_in = cur_in.unwrap_or(0);
            delta_out = cur_out.unwrap_or(0);
            delta_cached = cur_cached.unwrap_or(0);
            delta_reas = cur_reas.unwrap_or(0);
            delta_tot = total;
        } else {
            unmeasured_initial = true;
            unmeasured_base = total;
        }

        let prev_samples = existing.as_ref().map_or(0, |e| e.sample_count);
        let next_samples = if duplicate_ignored {
            prev_samples
        } else {
            prev_samples + 1
        };
        let is_comp_only =
            obs.completion_only || (next_samples == 1 && run_finished && delta_tot > 0);

        let reset_zero = (counter_dropped && total == 0).then_some(0);
        j.db.execute(
            "INSERT INTO todo_counter_state(
               counter_key,run,issue,counter_epoch,persona_id,harness,provider,model,quota_pool,
               last_input,last_output,last_cached,last_reasoning,last_total,
               unmeasured_baseline_tokens,first_ts_ms,last_ts_ms,sample_count,
               unmeasured_initial,completion_only,context_used,context_size
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?16,?17,?18,?19,?20,?21)
             ON CONFLICT(counter_key) DO UPDATE SET
               run=COALESCE(excluded.run, todo_counter_state.run),
               issue=COALESCE(excluded.issue, todo_counter_state.issue),
               counter_epoch=excluded.counter_epoch,
               persona_id=COALESCE(excluded.persona_id, todo_counter_state.persona_id),
               harness=COALESCE(excluded.harness, todo_counter_state.harness),
               provider=COALESCE(excluded.provider, todo_counter_state.provider),
               model=COALESCE(excluded.model, todo_counter_state.model),
               quota_pool=COALESCE(excluded.quota_pool, todo_counter_state.quota_pool),
               last_input=COALESCE(excluded.last_input, CASE WHEN excluded.counter_epoch != todo_counter_state.counter_epoch THEN NULL ELSE todo_counter_state.last_input END),
               last_output=COALESCE(excluded.last_output, CASE WHEN excluded.counter_epoch != todo_counter_state.counter_epoch THEN NULL ELSE todo_counter_state.last_output END),
               last_cached=COALESCE(excluded.last_cached, CASE WHEN excluded.counter_epoch != todo_counter_state.counter_epoch THEN NULL ELSE todo_counter_state.last_cached END),
               last_reasoning=COALESCE(excluded.last_reasoning, CASE WHEN excluded.counter_epoch != todo_counter_state.counter_epoch THEN NULL ELSE todo_counter_state.last_reasoning END),
               last_total=excluded.last_total,
               unmeasured_baseline_tokens=excluded.unmeasured_baseline_tokens,
               last_ts_ms=MAX(todo_counter_state.last_ts_ms, excluded.last_ts_ms),
               sample_count=excluded.sample_count,
               unmeasured_initial=excluded.unmeasured_initial,
               completion_only=excluded.completion_only,
               context_used=COALESCE(excluded.context_used, todo_counter_state.context_used),
               context_size=COALESCE(excluded.context_size, todo_counter_state.context_size)",
            params![
                key, run_id, issue_id, epoch, persona_id, harness, provider, model, quota_pool,
                cur_in.or(reset_zero), cur_out.or(reset_zero), cur_cached.or(reset_zero),
                cur_reas.or(reset_zero), cur_tot, unmeasured_base, ts_ms,
                next_samples, i64::from(unmeasured_initial), i64::from(is_comp_only),
                obs.context_used, obs.context_size,
            ],
        )
        .map_err(failure)?;

        if !duplicate_ignored
            && (delta_tot > 0
                || delta_in > 0
                || delta_out > 0
                || delta_cached > 0
                || delta_reas > 0
                || unmeasured_initial
                || is_comp_only)
        {
            j.db.execute(
                "INSERT INTO todo_token_increments(
                   ts_ms,counter_key,counter_epoch,run,issue,persona_id,harness,provider,model,supervisor_id,
                   delta_input,delta_output,delta_cached,delta_reasoning,delta_total,unmeasured_initial,completion_only
                 ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
                params![
                    ts_ms, key, epoch, run_id, issue_id, persona_id, harness, provider, model,
                    supervisor_id, delta_in, delta_out, delta_cached, delta_reas, delta_tot,
                    i64::from(unmeasured_initial), i64::from(is_comp_only),
                ],
            )
            .map_err(failure)?;
            let _ = j.db.execute(
                "DELETE FROM todo_token_increments WHERE seq <= COALESCE((SELECT MAX(seq) - ?1 FROM todo_token_increments), 0)",
                [MAX_TOKEN_INCREMENT_ROWS],
            );
        }

        if let Some(r) = run_id {
            // Lifetime totals retain work from previous epochs even after the
            // rolling increment series has been trimmed. An attach baseline is
            // known lifetime usage, but is never billed to the recent window.
            let attached_total = unmeasured_base
                .saturating_sub(existing.as_ref().map_or(0, |prev| prev.unmeasured_baseline));
            let lifetime_input = if attached_total > 0 {
                cur_in.unwrap_or(0)
            } else {
                delta_in
            };
            let lifetime_output = if attached_total > 0 {
                cur_out.unwrap_or(0)
            } else {
                delta_out
            };
            j.db.execute(
                "INSERT INTO todo_usage(run,input,output,total,used,capacity,changed_ms,cache_read)
                 SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8 FROM todo_runs WHERE run=?1
                 ON CONFLICT(run) DO UPDATE SET
                   input=COALESCE(todo_usage.input,0)+excluded.input,
                   output=COALESCE(todo_usage.output,0)+excluded.output,
                   cache_read=COALESCE(todo_usage.cache_read,0)+excluded.cache_read,
                   total=COALESCE(todo_usage.total,0)+excluded.total,
                   used=COALESCE(excluded.used, todo_usage.used),
                   capacity=COALESCE(excluded.capacity, todo_usage.capacity),
                   changed_ms=MAX(COALESCE(todo_usage.changed_ms,0), excluded.changed_ms)",
                params![
                    r,
                    lifetime_input,
                    lifetime_output,
                    delta_tot.saturating_add(attached_total),
                    obs.context_used,
                    obs.context_size,
                    ts_ms,
                    if attached_total > 0 {
                        cur_cached.unwrap_or(0)
                    } else {
                        delta_cached
                    }
                ],
            )
            .map_err(failure)?;
        }
    } else if obs.context_used.is_some() || obs.context_size.is_some() {
        j.db.execute(
            "INSERT INTO todo_counter_state(
               counter_key,run,issue,counter_epoch,persona_id,harness,provider,model,quota_pool,
               first_ts_ms,last_ts_ms,sample_count,context_used,context_size
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?10,0,?11,?12)
             ON CONFLICT(counter_key) DO UPDATE SET
               last_ts_ms=MAX(todo_counter_state.last_ts_ms, excluded.last_ts_ms),
               context_used=COALESCE(excluded.context_used, todo_counter_state.context_used),
               context_size=COALESCE(excluded.context_size, todo_counter_state.context_size)",
            params![
                key,
                run_id,
                issue_id,
                epoch,
                persona_id,
                harness,
                provider,
                model,
                quota_pool,
                ts_ms,
                obs.context_used,
                obs.context_size
            ],
        )
        .map_err(failure)?;
    }

    if model.is_some() || provider.is_some() || obs.reasoning_effort.is_some() {
        attribution::observe_resolved_model(
            j,
            run_id,
            issue_id,
            persona_id.as_deref(),
            harness.as_deref(),
            provider.as_deref(),
            model.as_deref(),
            obs.model_version.as_deref(),
            obs.reasoning_effort.as_deref(),
            ts_ms,
        );
    }

    let mut recorded_pool = None;
    if obs.remaining_pct.is_some()
        || obs.remaining_units.is_some()
        || obs.exhausted.is_some()
        || obs.reset_at_ms.is_some()
    {
        let qpool =
            quota_pool.unwrap_or_else(|| harness.clone().unwrap_or_else(|| "default-pool".into()));
        let pct = obs.remaining_pct.map(|p| p.clamp(0.0, 100.0));
        let exh = obs.exhausted.unwrap_or(false)
            || obs.remaining_units == Some(0)
            || pct.is_some_and(|p| p <= 0.0);
        j.db.execute(
            "INSERT INTO todo_quota_pool_samples(
               ts_ms,quota_pool,provider,agent_name,reset_at_ms,remaining_pct,remaining_units,limit_units,exhausted
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![ts_ms, qpool, provider, harness, obs.reset_at_ms, pct, obs.remaining_units, obs.limit_units, i64::from(exh)],
        )
        .map_err(failure)?;
        let _ = j.db.execute(
            "DELETE FROM todo_quota_pool_samples WHERE seq <= COALESCE((SELECT MAX(seq) - ?1 FROM todo_quota_pool_samples), 0)",
            [MAX_QUOTA_SAMPLE_ROWS],
        );
        if let Some(ref h) = harness {
            let headroom = match (obs.context_size, obs.context_used) {
                (Some(cap), Some(used)) => Some(cap.saturating_sub(used)),
                _ => None,
            };
            let _ = pool::record_quota(
                j,
                h,
                &pool::QuotaRow {
                    remaining: obs.remaining_units,
                    quota_limit: obs.limit_units,
                    context_headroom: headroom,
                    reset_at_ms: obs.reset_at_ms,
                    exhausted: exh,
                },
            );
        }
        recorded_pool = Some(qpool);
    }

    let comp_flag = obs.completion_only
        || existing.as_ref().is_some_and(|e| e.completion_only)
        || (existing.as_ref().is_none_or(|e| e.sample_count == 0) && run_finished && delta_tot > 0);
    Ok(IngestReceipt {
        counter_key: key,
        counter_epoch: epoch,
        delta_input: delta_in,
        delta_output: delta_out,
        delta_cached,
        delta_reasoning: delta_reas,
        delta_total: delta_tot,
        unmeasured_initial,
        completion_only: comp_flag,
        duplicate_ignored,
        quota_pool_recorded: recorded_pool,
    })
}
