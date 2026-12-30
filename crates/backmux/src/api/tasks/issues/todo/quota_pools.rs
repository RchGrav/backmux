//! Shared `quota_pool` grouping and single-reset-epoch `% points / hour` burn
//! calculation (`P2` / `#204` & `P3` / `#205`).
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default)]
pub(super) struct QuotaPoolState {
    pub quota_pool: String,
    pub provider: Option<String>,
    pub member_agents: Vec<String>,
    pub reset_at_ms: Option<i64>,
    pub remaining_pct: Option<f64>,
    pub remaining_units: Option<i64>,
    pub limit_units: Option<i64>,
    pub burn_pct_per_hour: Option<f64>,
    pub samples_in_epoch: usize,
    pub last_ts_ms: i64,
    pub exhausted: bool,
}

/// Group all quota observations by shared `quota_pool` and compute `% points / hour`
/// strictly from `>= 2` observations within the **current `reset_at_ms` epoch**.
pub(super) fn compute_quota_pools(
    j: &Journal,
    configured_pool: &[pool::PoolEntry],
    now_ms: i64,
) -> Result<Vec<QuotaPoolState>> {
    struct RawSample {
        ts_ms: i64,
        provider: Option<String>,
        agent_name: Option<String>,
        reset_at_ms: Option<i64>,
        remaining_pct: Option<f64>,
        remaining_units: Option<i64>,
        limit_units: Option<i64>,
        exhausted: bool,
    }

    let mut by_pool: BTreeMap<String, Vec<RawSample>> = BTreeMap::new();
    let mut members: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut pool_providers: BTreeMap<String, String> = BTreeMap::new();

    for entry in configured_pool {
        let prov = burn::infer_provider(
            entry.provider.as_deref(),
            entry.harness.as_deref().or(Some(&entry.name)),
            entry.model.as_deref(),
        );
        if let Some(qpool) = burn::default_quota_pool(
            entry.quota_pool.as_deref(),
            prov.as_deref(),
            entry.harness.as_deref().or(Some(&entry.name)),
        ) {
            members
                .entry(qpool.clone())
                .or_default()
                .insert(entry.name.clone());
            if let Some(p) = prov {
                pool_providers.entry(qpool).or_insert(p);
            }
        }
    }

    let mut stmt =
        j.db.prepare(
            "SELECT ts_ms,quota_pool,provider,agent_name,reset_at_ms,
                    remaining_pct,remaining_units,limit_units,exhausted
             FROM todo_quota_pool_samples WHERE ts_ms <= ?1 ORDER BY ts_ms ASC,seq ASC",
        )
        .map_err(failure)?;
    let rows = stmt
        .query_map([now_ms], |r| {
            Ok((
                r.get::<_, String>(1)?,
                RawSample {
                    ts_ms: r.get(0)?,
                    provider: r.get(2)?,
                    agent_name: r.get(3)?,
                    reset_at_ms: r.get(4)?,
                    remaining_pct: r.get(5)?,
                    remaining_units: r.get(6)?,
                    limit_units: r.get(7)?,
                    exhausted: r.get::<_, i64>(8)? != 0,
                },
            ))
        })
        .map_err(failure)?;
    for row in rows {
        let (qpool, s) = row.map_err(failure)?;
        if let Some(ref ag) = s.agent_name {
            members.entry(qpool.clone()).or_default().insert(ag.clone());
        }
        if let Some(ref p) = s.provider {
            pool_providers.insert(qpool.clone(), p.clone());
        }
        by_pool.entry(qpool).or_default().push(s);
    }

    let mut q_stmt =
        j.db.prepare(
            "SELECT harness,remaining,quota_limit,reset_at_ms,exhausted,updated_ms FROM todo_quota",
        )
        .map_err(failure)?;
    let q_rows = q_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, i64>(4)? != 0,
                r.get::<_, i64>(5)?,
            ))
        })
        .map_err(failure)?;
    for row in q_rows.flatten() {
        let (h, rem, lim, reset_ms, exh, upd_ms) = row;
        if upd_ms > now_ms
            || by_pool.values().any(|samples| {
                samples
                    .iter()
                    .any(|sample| sample.agent_name.as_deref() == Some(&h))
            })
        {
            continue;
        }
        let entry_opt = configured_pool.iter().find(|e| e.name == h);
        let prov = burn::infer_provider(
            entry_opt.and_then(|e| e.provider.as_deref()),
            entry_opt.and_then(|e| e.harness.as_deref()).or(Some(&h)),
            entry_opt.and_then(|e| e.model.as_deref()),
        );
        let qpool = burn::default_quota_pool(
            entry_opt.and_then(|e| e.quota_pool.as_deref()),
            prov.as_deref(),
            Some(&h),
        )
        .unwrap_or_else(|| h.clone());
        members.entry(qpool.clone()).or_default().insert(h.clone());
        if let Some(ref p) = prov {
            pool_providers
                .entry(qpool.clone())
                .or_insert_with(|| p.clone());
        }
        if !by_pool.contains_key(&qpool) {
            by_pool.entry(qpool).or_default().push(RawSample {
                ts_ms: upd_ms,
                provider: prov,
                agent_name: Some(h),
                reset_at_ms: reset_ms,
                remaining_pct: None,
                remaining_units: rem,
                limit_units: lim,
                exhausted: exh,
            });
        }
    }

    let mut out = Vec::new();
    for (qpool, samples) in by_pool {
        let Some(latest) = samples.last() else {
            continue;
        };
        if latest.reset_at_ms.is_some_and(|r| r <= now_ms) {
            out.push(QuotaPoolState {
                quota_pool: qpool.clone(),
                provider: pool_providers.get(&qpool).cloned(),
                member_agents: members
                    .remove(&qpool)
                    .map(|s| s.into_iter().collect())
                    .unwrap_or_default(),
                reset_at_ms: latest.reset_at_ms,
                remaining_pct: None,
                remaining_units: None,
                limit_units: latest.limit_units,
                burn_pct_per_hour: None,
                samples_in_epoch: 0,
                last_ts_ms: latest.ts_ms,
                exhausted: false,
            });
            continue;
        }
        let cur_reset = latest.reset_at_ms;
        let mut epoch_start = samples.len() - 1;
        while epoch_start > 0 {
            let prev = &samples[epoch_start - 1];
            let next = &samples[epoch_start];
            let reset_changed = prev.reset_at_ms != cur_reset;
            let jumped_up = match (prev.remaining_pct, next.remaining_pct) {
                (Some(p0), Some(p1)) => p1 > p0 + 5.0,
                _ => false,
            };
            if reset_changed || jumped_up {
                break;
            }
            epoch_start -= 1;
        }
        let epoch_slice = &samples[epoch_start..];
        let pct_points: Vec<(i64, f64)> = epoch_slice
            .iter()
            .filter_map(|s| Some((s.ts_ms, s.remaining_pct?)))
            .collect();
        let burn_pct_per_hour = if pct_points.len() >= 2 {
            let (t_first, p_first) = pct_points[0];
            let (t_last, p_last) = pct_points[pct_points.len() - 1];
            let dt_ms = t_last - t_first;
            (dt_ms > 0).then(|| ((p_first - p_last).max(0.0)) / ((dt_ms as f64) / 3_600_000.0))
        } else {
            None
        };
        let rem_pct = epoch_slice.iter().rev().find_map(|s| s.remaining_pct);
        let rem_units = epoch_slice.iter().rev().find_map(|s| s.remaining_units);
        let lim_units = epoch_slice.iter().rev().find_map(|s| s.limit_units);

        out.push(QuotaPoolState {
            quota_pool: qpool.clone(),
            provider: pool_providers.get(&qpool).cloned(),
            member_agents: members
                .remove(&qpool)
                .map(|s| s.into_iter().collect())
                .unwrap_or_default(),
            reset_at_ms: cur_reset,
            remaining_pct: rem_pct,
            remaining_units: rem_units,
            limit_units: lim_units,
            burn_pct_per_hour,
            samples_in_epoch: epoch_slice.len(),
            last_ts_ms: latest.ts_ms,
            exhausted: latest.exhausted
                || rem_units == Some(0)
                || rem_pct.is_some_and(|p| p <= 0.0),
        });
    }
    Ok(out)
}
