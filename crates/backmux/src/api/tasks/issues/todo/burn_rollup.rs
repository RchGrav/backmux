//! Rolling common-wall-window token/minute rollups, active reporter coverage,
//! and strict separation of billed usage vs quota windows vs context occupancy (`P2` / `#204`).
use super::*;
use std::collections::BTreeMap;

pub(super) use super::quota_pools::{compute_quota_pools, QuotaPoolState};

pub(super) const DEFAULT_WINDOW_SEC: i64 = 300;

#[derive(Default, Clone)]
struct TokenBucket {
    input: i64,
    output: i64,
    cached: i64,
    reasoning: i64,
    total: i64,
    samples: usize,
    last_ts_ms: i64,
    unmeasured_initial: bool,
    completion_only: bool,
}

impl TokenBucket {
    fn add(&mut self, sample: &Self) {
        self.input = self.input.saturating_add(sample.input);
        self.output = self.output.saturating_add(sample.output);
        self.cached = self.cached.saturating_add(sample.cached);
        self.reasoning = self.reasoning.saturating_add(sample.reasoning);
        self.total = self.total.saturating_add(sample.total);
        self.samples += sample.samples;
        self.last_ts_ms = self.last_ts_ms.max(sample.last_ts_ms);
        self.unmeasured_initial |= sample.unmeasured_initial;
        self.completion_only |= sample.completion_only;
    }

    fn to_json(&self, key_field: &str, key_val: Value, window_sec: f64, now_ms: i64) -> Value {
        let rate = (self.total as f64) * 60.0 / window_sec.max(1.0);
        let mut obj = serde_json::Map::new();
        obj.insert(key_field.into(), key_val);
        obj.insert("tokens_per_min".into(), json!(rate));
        obj.insert("input_tokens".into(), json!(self.input));
        obj.insert("output_tokens".into(), json!(self.output));
        obj.insert("cached_tokens".into(), json!(self.cached));
        obj.insert("reasoning_tokens".into(), json!(self.reasoning));
        obj.insert("total_tokens".into(), json!(self.total));
        obj.insert("samples".into(), json!(self.samples));
        obj.insert(
            "sample_age_ms".into(),
            if self.last_ts_ms > 0 {
                json!(now_ms.saturating_sub(self.last_ts_ms))
            } else {
                Value::Null
            },
        );
        if self.unmeasured_initial {
            obj.insert("unmeasured_initial_interval".into(), json!(true));
        }
        if self.completion_only {
            obj.insert("delayed_or_completion_only".into(), json!(true));
        }
        Value::Object(obj)
    }
}

pub(super) fn compute_burn_report(
    j: &Journal,
    configured_pool: &[pool::PoolEntry],
    window_sec_opt: Option<i64>,
    now_opt: Option<i64>,
) -> Result<Value> {
    let now_ms = now_opt.unwrap_or_else(now);
    let window_sec = window_sec_opt
        .unwrap_or(DEFAULT_WINDOW_SEC)
        .clamp(1, 86_400);
    let cutoff_ms = now_ms.saturating_sub(window_sec * 1000);
    let elapsed_s = window_sec as f64;

    let mut team = TokenBucket::default();
    let mut by_run: BTreeMap<i64, TokenBucket> = BTreeMap::new();
    let mut by_persona: BTreeMap<String, TokenBucket> = BTreeMap::new();
    let mut by_provider: BTreeMap<String, TokenBucket> = BTreeMap::new();
    let mut by_model: BTreeMap<String, TokenBucket> = BTreeMap::new();
    let mut by_supervisor: BTreeMap<String, TokenBucket> = BTreeMap::new();
    let mut unmeasured_cnt = 0usize;
    let mut completion_only_cnt = 0usize;

    let mut stmt =
        j.db.prepare(
            "SELECT i.ts_ms, i.run, i.persona_id, i.provider, i.model,
                    i.supervisor_id,
                    i.delta_input, i.delta_output, i.delta_cached, i.delta_reasoning, i.delta_total,
                    i.unmeasured_initial, i.completion_only
             FROM todo_token_increments i
             WHERE i.ts_ms > ?1 AND i.ts_ms <= ?2
             ORDER BY i.seq ASC",
        )
        .map_err(failure)?;
    let rows = stmt
        .query_map(params![cutoff_ms, now_ms], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)? != 0,
                r.get::<_, i64>(12)? != 0,
            ))
        })
        .map_err(failure)?;

    for row in rows {
        let (ts, run_opt, pid_opt, prov_opt, mod_opt, sup_opt, di, do_, dc, dr, dt, unm, comp) =
            row.map_err(failure)?;
        if unm {
            unmeasured_cnt += 1;
        }
        if comp {
            completion_only_cnt += 1;
        }
        let sample = TokenBucket {
            input: di,
            output: do_,
            cached: dc,
            reasoning: dr,
            total: dt,
            samples: 1,
            last_ts_ms: ts,
            unmeasured_initial: unm,
            completion_only: comp,
        };
        team.add(&sample);
        if let Some(r) = run_opt {
            by_run.entry(r).or_default().add(&sample);
        }
        by_persona
            .entry(pid_opt.unwrap_or_else(|| "unattributed".into()))
            .or_default()
            .add(&sample);
        by_provider
            .entry(prov_opt.unwrap_or_else(|| "unknown".into()))
            .or_default()
            .add(&sample);
        by_model
            .entry(mod_opt.unwrap_or_else(|| "unknown".into()))
            .or_default()
            .add(&sample);
        by_supervisor
            .entry(sup_opt.unwrap_or_else(|| "unsupervised".into()))
            .or_default()
            .add(&sample);
    }

    let sort_desc = |mut v: Vec<Value>| {
        v.sort_by(|a, b| {
            let ra = a["tokens_per_min"].as_f64().unwrap_or(0.0);
            let rb = b["tokens_per_min"].as_f64().unwrap_or(0.0);
            rb.partial_cmp(&ra).unwrap_or(std::cmp::Ordering::Equal)
        });
        v
    };

    let run_vec = sort_desc(
        by_run
            .into_iter()
            .map(|(k, b)| b.to_json("run", json!(k), elapsed_s, now_ms))
            .collect(),
    );
    let persona_vec = sort_desc(
        by_persona
            .into_iter()
            .map(|(k, b)| b.to_json("persona_id", json!(k), elapsed_s, now_ms))
            .collect(),
    );
    let provider_vec = sort_desc(
        by_provider
            .into_iter()
            .map(|(k, b)| b.to_json("provider", json!(k), elapsed_s, now_ms))
            .collect(),
    );
    let model_vec = sort_desc(
        by_model
            .into_iter()
            .map(|(k, b)| b.to_json("model", json!(k), elapsed_s, now_ms))
            .collect(),
    );
    let sup_vec = sort_desc(
        by_supervisor
            .into_iter()
            .map(|(k, b)| b.to_json("supervisor_id", json!(k), elapsed_s, now_ms))
            .collect(),
    );

    let mut active_stmt = j
        .db
        .prepare(
            "SELECT r.run, r.issue, r.agent, t.supervisor_id,
                    (SELECT MAX(c.last_ts_ms) FROM todo_counter_state c WHERE c.run=r.run AND c.sample_count > 0),
                    (SELECT MAX(c.context_used) FROM todo_counter_state c WHERE c.run=r.run),
                    (SELECT MAX(c.context_size) FROM todo_counter_state c WHERE c.run=r.run),
                    (SELECT c.persona_id FROM todo_counter_state c WHERE c.run=r.run AND c.persona_id IS NOT NULL LIMIT 1)
             FROM todo_runs r
             LEFT JOIN todo_tickets t ON t.issue = r.issue
             WHERE r.status='running'
             ORDER BY r.run ASC",
        )
        .map_err(failure)?;
    let (mut active_total, mut active_reporting) = (0usize, 0usize);
    let (mut missing_reporters, mut active_samples, mut context_gauges) =
        (Vec::new(), Vec::new(), Vec::new());

    let act_rows = active_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(failure)?;
    for row in act_rows {
        let (run_id, iss_id, agent, sup_id, last_ts, ctx_used, ctx_size, pid) =
            row.map_err(failure)?;
        active_total += 1;
        if let Some(ts) = last_ts {
            active_reporting += 1;
            active_samples.push(json!({
                "run": run_id, "issue_id": iss_id, "agent": agent, "persona_id": pid,
                "current_supervisor_id": sup_id, "sample_age_ms": now_ms.saturating_sub(ts),
            }));
        } else {
            missing_reporters.push(json!({
                "run": run_id, "issue_id": iss_id, "agent": agent, "persona_id": pid,
                "current_supervisor_id": sup_id, "sample_age_ms": Value::Null,
            }));
        }
        if ctx_used.is_some() || ctx_size.is_some() {
            let headroom = match (ctx_size, ctx_used) {
                (Some(cap), Some(u)) => Some(cap.saturating_sub(u)),
                _ => None,
            };
            let occ_pct = match (ctx_size, ctx_used) {
                (Some(cap), Some(u)) if cap > 0 => Some((u as f64) * 100.0 / (cap as f64)),
                _ => None,
            };
            context_gauges.push(json!({
                "run": run_id, "issue_id": iss_id, "agent": agent, "persona_id": pid,
                "context_used": ctx_used, "context_size": ctx_size,
                "context_headroom": headroom, "occupancy_pct": occ_pct,
                "sample_age_ms": last_ts.map(|t| now_ms.saturating_sub(t)),
            }));
        }
    }

    let mut standalone_ctx = j
        .db
        .prepare(
            "SELECT counter_key, persona_id, harness, context_used, context_size, last_ts_ms
             FROM todo_counter_state
             WHERE run IS NULL AND (context_used IS NOT NULL OR context_size IS NOT NULL) AND last_ts_ms > ?1",
        )
        .map_err(failure)?;
    let s_rows = standalone_ctx
        .query_map([cutoff_ms], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(failure)?;
    for (ck, pid, h, cu, cs, lts) in s_rows.flatten() {
        let headroom = match (cs, cu) {
            (Some(cap), Some(u)) => Some(cap.saturating_sub(u)),
            _ => None,
        };
        let occ_pct = match (cs, cu) {
            (Some(cap), Some(u)) if cap > 0 => Some((u as f64) * 100.0 / (cap as f64)),
            _ => None,
        };
        context_gauges.push(json!({
            "counter_key": ck, "agent": h, "persona_id": pid,
            "context_used": cu, "context_size": cs,
            "context_headroom": headroom, "occupancy_pct": occ_pct,
            "sample_age_ms": now_ms.saturating_sub(lts),
        }));
    }

    let pools_json: Vec<Value> = compute_quota_pools(j, configured_pool, now_ms)?
        .into_iter()
        .map(|p| {
            json!({
                "quota_pool": p.quota_pool, "provider": p.provider,
                "member_agents": p.member_agents, "remaining_pct": p.remaining_pct,
                "remaining_units": p.remaining_units, "limit_units": p.limit_units,
                "reset_at_ms": p.reset_at_ms, "burn_pct_per_hour": p.burn_pct_per_hour,
                "samples_in_epoch": p.samples_in_epoch,
                "sample_age_ms": now_ms.saturating_sub(p.last_ts_ms),
                "exhausted": p.exhausted,
            })
        })
        .collect();

    Ok(json!({
        "window_sec": window_sec,
        "generated_ms": now_ms,
        "billed_usage": {
            "team_tokens_per_min": (team.total as f64) * 60.0 / elapsed_s,
            "input_tokens": team.input,
            "output_tokens": team.output,
            "cached_tokens": team.cached,
            "reasoning_tokens": team.reasoning,
            "total_tokens": team.total,
            "unmeasured_initial_count": unmeasured_cnt,
            "delayed_or_completion_only_count": completion_only_cnt,
            "by_run": run_vec,
            "by_persona": persona_vec,
            "by_provider": provider_vec,
            "by_model": model_vec,
            "by_supervisor": sup_vec,
        },
        "quota_pools": pools_json,
        "context_occupancy": context_gauges,
        "reporter_coverage": {
            "active_runs_total": active_total,
            "active_runs_reporting": active_reporting,
            "coverage_complete": active_reporting == active_total,
            "reporting": active_samples,
            "missing_reporters": missing_reporters,
        },
    }))
}
