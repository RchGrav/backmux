//! Multi-harness pool configuration, quota tracking, and capacity-aware selection.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_quota(
  harness TEXT PRIMARY KEY,
  remaining INTEGER,
  quota_limit INTEGER,
  context_headroom INTEGER,
  reset_at_ms INTEGER,
  exhausted INTEGER NOT NULL DEFAULT 0,
  updated_ms INTEGER NOT NULL
);";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum RunnerKind {
    #[default]
    Acp,
    Native,
    Interactive,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum HarnessRole {
    Worker,
    Reviewer,
    Orchestrator,
    #[default]
    Any,
}

impl HarnessRole {
    pub fn matches(self, wanted: Self) -> bool {
        self == Self::Any || wanted == Self::Any || self == wanted
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PoolEntry {
    pub name: String,
    pub harness: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub cost_tier: Option<String>,
    pub quota_pool: Option<String>,
    pub runner: Option<RunnerKind>,
    pub mode: Option<RunnerKind>,
    pub existing_agent: Option<String>,
    pub workspace: Option<String>,
    pub command: Option<Vec<String>>,
    pub roles: Vec<HarnessRole>,
    pub strengths: Vec<String>,
    pub max_concurrent: Option<usize>,
    pub quota_limit: Option<i64>,
    pub min_context_headroom: Option<i64>,
    pub host: Option<String>,
    pub remote_root: Option<String>,
    pub remote_repo: Option<String>,
    pub env: BTreeMap<String, String>,
}

impl PoolEntry {
    pub fn accepts_role(&self, wanted: HarnessRole) -> bool {
        if self.roles.is_empty() {
            return true;
        }
        self.roles.iter().any(|r| r.matches(wanted))
    }

    pub fn effective_runner(&self, default_runner: RunnerKind) -> RunnerKind {
        if self.existing_agent.is_some() {
            RunnerKind::Interactive
        } else {
            self.mode.or(self.runner).unwrap_or(default_runner)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct QuotaRow {
    pub remaining: Option<i64>,
    pub quota_limit: Option<i64>,
    pub context_headroom: Option<i64>,
    pub reset_at_ms: Option<i64>,
    pub exhausted: bool,
}

pub(super) fn record_quota(j: &Journal, harness: &str, q: &QuotaRow) -> Result<()> {
    if harness.trim().is_empty() {
        return Ok(());
    }
    let exhausted = q.exhausted || q.remaining == Some(0);
    j.db.execute(
        "INSERT INTO todo_quota(harness,remaining,quota_limit,context_headroom,reset_at_ms,exhausted,updated_ms)
         VALUES(?1,?2,?3,?4,?5,?6,?7)
         ON CONFLICT(harness) DO UPDATE SET
           remaining=coalesce(excluded.remaining,remaining),
           quota_limit=coalesce(excluded.quota_limit,quota_limit),
           context_headroom=coalesce(excluded.context_headroom,context_headroom),
           reset_at_ms=coalesce(excluded.reset_at_ms,reset_at_ms),
           exhausted=excluded.exhausted,
           updated_ms=excluded.updated_ms",
        params![
            harness,
            q.remaining,
            q.quota_limit,
            q.context_headroom,
            q.reset_at_ms,
            i64::from(exhausted),
            now()
        ],
    )
    .map_err(failure)?;
    Ok(())
}

pub(super) fn load_quota(j: &Journal, harness: &str) -> Option<QuotaRow> {
    j.db.query_row(
        "SELECT remaining,quota_limit,context_headroom,reset_at_ms,exhausted FROM todo_quota WHERE harness=?",
        [harness],
        |r| {
            Ok(QuotaRow {
                remaining: r.get(0)?,
                quota_limit: r.get(1)?,
                context_headroom: r.get(2)?,
                reset_at_ms: r.get(3)?,
                exhausted: r.get::<_, i64>(4)? != 0,
            })
        },
    )
    .ok()
}

pub(super) fn is_exhausted(q: Option<&QuotaRow>, now_ms: i64) -> bool {
    let Some(q) = q else { return false };
    if q.reset_at_ms.is_some_and(|t| t <= now_ms) {
        return false;
    }
    q.exhausted || q.remaining == Some(0)
}

/// Capacity stays in its own quota pool's units. A configured limit alone is
/// not an observation, and a passed reset deadline does not prove replenishment.
pub(super) struct CapacityState {
    pub remaining_pct: Option<f64>,
    pub remaining_units: Option<i64>,
    pub observed: bool,
    pub nearly_depleted: bool,
    pub burn_risk: bool,
}

pub(super) fn capacity_state(
    entry: &PoolEntry,
    quota: Option<&QuotaRow>,
    shared: Option<&burn_rollup::QuotaPoolState>,
    now_ms: i64,
) -> CapacityState {
    let quota = quota.filter(|q| q.reset_at_ms.is_none_or(|t| t > now_ms));
    let shared = shared.filter(|q| q.reset_at_ms.is_none_or(|t| t > now_ms));
    let remaining_units = shared
        .and_then(|q| q.remaining_units)
        .or_else(|| quota.and_then(|q| q.remaining));
    let limit = shared
        .and_then(|q| q.limit_units)
        .or_else(|| quota.and_then(|q| q.quota_limit))
        .or(entry.quota_limit);
    let remaining_pct = shared
        .and_then(|q| q.remaining_pct)
        .or_else(|| Some(100.0 * remaining_units? as f64 / limit.filter(|n| *n > 0)? as f64));
    // Project this pool's measured burn to its own reset deadline. Never compare
    // token counts, quota units or percentage-point rates between providers.
    let burn_risk =
        shared.is_some_and(
            |q| match (q.burn_pct_per_hour, remaining_pct, q.reset_at_ms) {
                (Some(burn), Some(remaining), Some(reset)) if burn > 0.0 => {
                    burn * (reset - now_ms) as f64 / 3_600_000.0 >= remaining
                }
                _ => false,
            },
        );
    CapacityState {
        remaining_pct,
        remaining_units,
        observed: remaining_pct.is_some() || remaining_units.is_some(),
        nearly_depleted: remaining_pct.is_some_and(|pct| pct < 15.0)
            || remaining_units.is_some_and(|units| units <= 0),
        burn_risk,
    }
}

/// Return true when `pool` defines at least one entry for `role` allowed to
/// review work implemented by `exclude` (ignoring temporary quota/concurrency).
/// An empty pool (single-harness mode) only allows review when `!require_distinct`.
pub(super) fn has_configured_role(
    pool: &[PoolEntry],
    role: HarnessRole,
    exclude: Option<&str>,
    require_distinct: bool,
) -> bool {
    if pool.is_empty() {
        return !require_distinct;
    }
    pool.iter().any(|entry| {
        entry.accepts_role(role)
            && !(require_distinct && exclude.is_some_and(|ex| !ex.is_empty() && entry.name == ex))
    })
}

pub(super) fn has_configured_reviewer(
    pool: &[PoolEntry],
    exclude: Option<&str>,
    require_distinct: bool,
) -> bool {
    has_configured_role(pool, HarnessRole::Reviewer, exclude, require_distinct)
}

/// Select the best available harness from `pool` for `role`, avoiding exhausted
/// harnesses, respecting per-harness concurrency caps, and enforcing distinct
/// reviewer selection when `require_distinct` is true.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn select_entry<'a>(
    pool: &'a [PoolEntry],
    j: &Journal,
    role: HarnessRole,
    active_counts: &BTreeMap<String, usize>,
    exclude_agent: Option<&str>,
    remaining_subtasks: i64,
    require_distinct: bool,
) -> Option<&'a PoolEntry> {
    select_entry_with_hosts(
        pool,
        j,
        role,
        active_counts,
        &BTreeMap::new(),
        None,
        exclude_agent,
        remaining_subtasks,
        require_distinct,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(super) fn select_entry_with_hosts<'a>(
    pool: &'a [PoolEntry],
    j: &Journal,
    role: HarnessRole,
    active_counts: &BTreeMap<String, usize>,
    host_counts: &BTreeMap<String, usize>,
    max_per_host: Option<usize>,
    exclude_agent: Option<&str>,
    _remaining_subtasks: i64,
    require_distinct: bool,
) -> Option<&'a PoolEntry> {
    let now_ms = now();
    let qpools = burn_rollup::compute_quota_pools(j, pool, now_ms).unwrap_or_default();
    let qmap: BTreeMap<String, &burn_rollup::QuotaPoolState> =
        qpools.iter().map(|q| (q.quota_pool.clone(), q)).collect();
    // Prefer healthy observed capacity, then spread load without equating units.
    type Rank = (u8, u8, usize, usize);
    let mut candidates: Vec<(&PoolEntry, Rank)> = Vec::new();
    for (idx, entry) in pool.iter().enumerate() {
        if !entry.accepts_role(role) {
            continue;
        }
        if let (Some(h), Some(cap)) = (&entry.host, max_per_host) {
            if host_counts.get(h).copied().unwrap_or(0) >= cap {
                continue;
            }
        }
        if require_distinct
            && matches!(role, HarnessRole::Reviewer | HarnessRole::Orchestrator)
            && exclude_agent.is_some_and(|ex| !ex.is_empty() && entry.name == ex)
        {
            continue;
        }
        let active = active_counts.get(&entry.name).copied().unwrap_or(0);
        if entry.max_concurrent.is_some_and(|cap| active >= cap) {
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
        let qstate = qpool_name.as_deref().and_then(|qp| qmap.get(qp).copied());
        let quota = load_quota(j, &entry.name);
        if is_exhausted(quota.as_ref(), now_ms) || qstate.is_some_and(|qs| qs.exhausted) {
            continue;
        }
        let headroom = quota.as_ref().and_then(|q| q.context_headroom);
        let low_headroom = match (entry.min_context_headroom, headroom) {
            (Some(min), Some(cur)) if cur < min => 1u8,
            _ => 0u8,
        };
        let capacity = capacity_state(entry, quota.as_ref(), qstate, now_ms);
        let deficit = u8::from(capacity.nearly_depleted || capacity.burn_risk) * 2;
        let key = (
            low_headroom.saturating_add(deficit),
            u8::from(!capacity.observed),
            active,
            idx,
        );
        candidates.push((entry, key));
    }
    candidates.sort_by_key(|(_, k)| *k);
    candidates.into_iter().next().map(|(e, _)| e)
}

pub(super) fn pool_summary(j: &Journal) -> Result<Value> {
    let mut stmt =
        j.db.prepare(
            "SELECT harness,remaining,quota_limit,context_headroom,reset_at_ms,exhausted,updated_ms
             FROM todo_quota ORDER BY harness",
        )
        .map_err(failure)?;
    let rows = stmt
        .query_map([], |r| {
            Ok(json!({
                "harness": r.get::<_, String>(0)?,
                "remaining": r.get::<_, Option<i64>>(1)?,
                "quota_limit": r.get::<_, Option<i64>>(2)?,
                "context_headroom": r.get::<_, Option<i64>>(3)?,
                "reset_at_ms": r.get::<_, Option<i64>>(4)?,
                "exhausted": r.get::<_, i64>(5)? != 0,
                "updated_ms": r.get::<_, i64>(6)?,
            }))
        })
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_distinct_reviewer_and_fails_over_exhausted_worker() {
        let j = open(Path::new("/missing-backmux-test/pool"), false).unwrap();
        let pool = vec![
            PoolEntry {
                name: "worker-a".into(),
                roles: vec![HarnessRole::Worker],
                quota_limit: Some(10),
                ..Default::default()
            },
            PoolEntry {
                name: "worker-b".into(),
                roles: vec![HarnessRole::Worker, HarnessRole::Reviewer],
                quota_limit: Some(10),
                ..Default::default()
            },
            PoolEntry {
                name: "rev-a".into(),
                roles: vec![HarnessRole::Reviewer],
                min_context_headroom: Some(1000),
                ..Default::default()
            },
        ];
        let active = BTreeMap::new();
        // Initially worker-a is chosen.
        assert_eq!(
            select_entry(&pool, &j, HarnessRole::Worker, &active, None, 2, true)
                .unwrap()
                .name,
            "worker-a"
        );
        // Once worker-a is exhausted, failover picks worker-b.
        record_quota(
            &j,
            "worker-a",
            &QuotaRow {
                remaining: Some(0),
                exhausted: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            select_entry(&pool, &j, HarnessRole::Worker, &active, None, 2, true)
                .unwrap()
                .name,
            "worker-b"
        );
        // Distinct reviewer avoids worker-b when worker-b implemented the ticket.
        assert_eq!(
            select_entry(
                &pool,
                &j,
                HarnessRole::Reviewer,
                &active,
                Some("worker-b"),
                1,
                true
            )
            .unwrap()
            .name,
            "rev-a"
        );
        // Context headroom check favors rev-a with headroom over low-headroom worker-b.
        record_quota(
            &j,
            "rev-a",
            &QuotaRow {
                context_headroom: Some(500),
                ..Default::default()
            },
        )
        .unwrap();
        record_quota(
            &j,
            "worker-b",
            &QuotaRow {
                remaining: Some(10),
                context_headroom: Some(2000),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            select_entry(
                &pool,
                &j,
                HarnessRole::Reviewer,
                &active,
                Some("worker-a"),
                1,
                true
            )
            .unwrap()
            .name,
            "worker-b"
        );
    }

    #[test]
    fn checks_configured_reviewer_availability() {
        // Empty pool (single-harness mode) cannot satisfy distinct review.
        assert!(!has_configured_reviewer(&[], None, true));
        assert!(!has_configured_reviewer(&[], Some("codex"), true));
        assert!(has_configured_reviewer(&[], Some("codex"), false));

        // Single worker-only pool has no reviewer regardless of require_distinct.
        let worker_only = vec![PoolEntry {
            name: "worker-a".into(),
            roles: vec![HarnessRole::Worker],
            ..Default::default()
        }];
        assert!(!has_configured_reviewer(
            &worker_only,
            Some("worker-a"),
            true
        ));
        assert!(!has_configured_reviewer(
            &worker_only,
            Some("worker-a"),
            false
        ));

        // Single worker+reviewer pool rejects self-review when distinct is required.
        let combo = vec![PoolEntry {
            name: "solo".into(),
            roles: vec![HarnessRole::Worker, HarnessRole::Reviewer],
            ..Default::default()
        }];
        assert!(!has_configured_reviewer(&combo, Some("solo"), true));
        assert!(has_configured_reviewer(&combo, Some("solo"), false));
        assert!(has_configured_reviewer(&combo, Some("other"), true));
    }
}
