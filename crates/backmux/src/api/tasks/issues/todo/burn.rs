//! Bounded cumulative-counter epoch differencing schema, types, and subset-safe
//! token normalization (`P2` / `#204`).
use super::*;
use serde::{Deserialize, Serialize};

pub(super) use super::burn_ingest::ingest_observation;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_counter_state(
  counter_key TEXT PRIMARY KEY,
  run INTEGER,
  issue INTEGER,
  counter_epoch INTEGER NOT NULL DEFAULT 1,
  persona_id TEXT,
  harness TEXT,
  provider TEXT,
  model TEXT,
  quota_pool TEXT,
  last_input INTEGER,
  last_output INTEGER,
  last_cached INTEGER,
  last_reasoning INTEGER,
  last_total INTEGER,
  unmeasured_baseline_tokens INTEGER NOT NULL DEFAULT 0,
  first_ts_ms INTEGER NOT NULL,
  last_ts_ms INTEGER NOT NULL,
  sample_count INTEGER NOT NULL DEFAULT 0,
  unmeasured_initial INTEGER NOT NULL DEFAULT 0,
  completion_only INTEGER NOT NULL DEFAULT 0,
  context_used INTEGER,
  context_size INTEGER
);
CREATE INDEX IF NOT EXISTS idx_todo_cstate_run ON todo_counter_state(run);
CREATE TABLE IF NOT EXISTS todo_token_increments(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms INTEGER NOT NULL,
  counter_key TEXT NOT NULL,
  counter_epoch INTEGER NOT NULL,
  run INTEGER,
  issue INTEGER,
  persona_id TEXT,
  harness TEXT,
  provider TEXT,
  model TEXT,
  supervisor_id TEXT,
  delta_input INTEGER NOT NULL DEFAULT 0,
  delta_output INTEGER NOT NULL DEFAULT 0,
  delta_cached INTEGER NOT NULL DEFAULT 0,
  delta_reasoning INTEGER NOT NULL DEFAULT 0,
  delta_total INTEGER NOT NULL DEFAULT 0,
  unmeasured_initial INTEGER NOT NULL DEFAULT 0,
  completion_only INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_todo_tok_inc_ts ON todo_token_increments(ts_ms);
CREATE INDEX IF NOT EXISTS idx_todo_tok_inc_run ON todo_token_increments(run, ts_ms);
CREATE TABLE IF NOT EXISTS todo_quota_pool_samples(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  ts_ms INTEGER NOT NULL,
  quota_pool TEXT NOT NULL,
  provider TEXT,
  agent_name TEXT,
  reset_at_ms INTEGER,
  remaining_pct REAL,
  remaining_units INTEGER,
  limit_units INTEGER,
  exhausted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_todo_qpool_ts ON todo_quota_pool_samples(quota_pool, ts_ms);";

pub(super) const MAX_TOKEN_INCREMENT_ROWS: i64 = 4096;
pub(super) const MAX_QUOTA_SAMPLE_ROWS: i64 = 1024;

pub(super) fn infer_provider(
    explicit: Option<&str>,
    harness: Option<&str>,
    model: Option<&str>,
) -> Option<String> {
    if let Some(p) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(p.to_ascii_lowercase());
    }
    if let Some(m) = model.map(str::trim).filter(|s| !s.is_empty()) {
        let ml = m.to_ascii_lowercase();
        if ml.starts_with("gemini")
            || ml.contains("neon")
            || ml.contains("helium")
            || ml.contains("carbon")
        {
            return Some("google".into());
        }
        if ml.starts_with("gpt-")
            || ml.starts_with("o1")
            || ml.starts_with("o3")
            || ml.starts_with("o4")
            || ml.contains("codex")
        {
            return Some("openai".into());
        }
        if ml.starts_with("claude") {
            return Some("anthropic".into());
        }
    }
    let h = harness
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_ascii_lowercase();
    if h.contains("agy") || h.contains("antigravity") || h.contains("gemini") {
        Some("google".into())
    } else if h.contains("codex") || h.contains("openai") {
        Some("openai".into())
    } else if h.contains("claude") {
        Some("anthropic".into())
    } else {
        None
    }
}

pub(super) fn default_quota_pool(
    explicit: Option<&str>,
    provider: Option<&str>,
    harness: Option<&str>,
) -> Option<String> {
    if let Some(q) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(q.to_string());
    }
    if let Some(p) = provider.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(format!("{}-default", p.to_ascii_lowercase()));
    }
    infer_provider(None, harness, None).map(|p| format!("{p}-default"))
}

/// Compute effective cumulative total tokens WITHOUT double-counting subsets.
pub(super) fn effective_cumulative_total(
    input: Option<i64>,
    output: Option<i64>,
    reported_total: Option<i64>,
) -> Option<i64> {
    if let Some(tot) = reported_total.filter(|&v| v >= 0) {
        return Some(tot);
    }
    match (input.filter(|&v| v >= 0), output.filter(|&v| v >= 0)) {
        (Some(i), Some(o)) => Some(i.saturating_add(o)),
        (Some(i), None) => Some(i),
        (None, Some(o)) => Some(o),
        (None, None) => None,
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct UsageObservation {
    pub counter_key: Option<String>,
    pub counter_id: Option<String>,
    pub run: Option<i64>,
    pub issue: Option<i64>,
    pub session_id: Option<String>,
    pub persona_id: Option<String>,
    pub harness: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub model_version: Option<String>,
    pub reasoning_effort: Option<String>,
    pub quota_pool: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cached_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub total_tokens: Option<i64>,
    pub context_used: Option<i64>,
    pub context_size: Option<i64>,
    pub remaining_pct: Option<f64>,
    pub remaining_units: Option<i64>,
    pub limit_units: Option<i64>,
    pub reset_at_ms: Option<i64>,
    pub exhausted: Option<bool>,
    pub ts_ms: Option<i64>,
    pub has_start_baseline: Option<bool>,
    pub completion_only: bool,
    pub explicit_reset: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct IngestReceipt {
    pub counter_key: String,
    pub counter_epoch: i64,
    pub delta_input: i64,
    pub delta_output: i64,
    pub delta_cached: i64,
    pub delta_reasoning: i64,
    pub delta_total: i64,
    pub unmeasured_initial: bool,
    pub completion_only: bool,
    pub duplicate_ignored: bool,
    pub quota_pool_recorded: Option<String>,
}

pub(super) fn seed_run_baseline(
    j: &Journal,
    run: i64,
    issue: i64,
    started_ms: i64,
    metadata: &UsageObservation,
) {
    let key = format!("run:{run}:main");
    let persona_id = metadata.persona_id.as_deref();
    let harness = metadata.harness.as_deref();
    let model = metadata.model.as_deref();
    let prov = metadata
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let qpool = default_quota_pool(metadata.quota_pool.as_deref(), prov.as_deref(), harness);
    let _ = j.db.execute(
        "INSERT OR IGNORE INTO todo_counter_state(
           counter_key,run,issue,counter_epoch,persona_id,harness,provider,model,quota_pool,
           last_input,last_output,last_cached,last_reasoning,last_total,
           unmeasured_baseline_tokens,first_ts_ms,last_ts_ms,sample_count,unmeasured_initial,completion_only
         ) VALUES(?1,?2,?3,1,?4,?5,?6,?7,?8,0,0,0,0,0,0,?9,?9,0,0,0)",
        params![key, run, issue, persona_id, harness, prov, model, qpool, started_ms],
    );
}

pub(super) fn resolve_counter_key(obs: &UsageObservation) -> String {
    if let Some(k) = obs
        .counter_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return k.to_string();
    }
    let cid = obs
        .counter_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("main");
    if let Some(sid) = obs
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return format!("session:{sid}:{cid}");
    }
    if let Some(r) = obs.run {
        return format!("run:{r}:{cid}");
    }
    if let Some(pid) = obs
        .persona_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return format!("persona:{pid}:{cid}");
    }
    let h = obs.harness.as_deref().unwrap_or("agent");
    format!("harness:{h}:{cid}")
}
