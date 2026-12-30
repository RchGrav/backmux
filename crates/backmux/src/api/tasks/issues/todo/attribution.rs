//! Persona continuity across models, competing track/language metadata,
//! structured benchmark/maintainability metrics, and multi-model interval
//! persistence (`P1` / `#203` + Rust vs Blood track comparison).
use super::*;
use serde::{Deserialize, Serialize};

pub(super) use super::attribution_hooks::{
    observe_resolved_model, record_review_transition_attribution,
};

#[cfg(test)]
pub(super) use super::attribution_hooks::link_coin_award_idempotent;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_attempts(
  attempt_id INTEGER PRIMARY KEY AUTOINCREMENT,
  issue INTEGER NOT NULL REFERENCES issues(id),
  run INTEGER REFERENCES todo_runs(run),
  external_key TEXT UNIQUE,
  persona_id TEXT,
  persona_name TEXT,
  role TEXT NOT NULL,
  harness TEXT,
  provider TEXT,
  resolved_model TEXT,
  model_version TEXT,
  reasoning_effort TEXT,
  task_family TEXT,
  complexity TEXT,
  track TEXT,
  language TEXT,
  attempt_kind TEXT,
  metrics_json TEXT,
  started_ms INTEGER NOT NULL,
  finished_ms INTEGER,
  retries INTEGER NOT NULL DEFAULT 0,
  review_findings INTEGER NOT NULL DEFAULT 0,
  rework_count INTEGER NOT NULL DEFAULT 0,
  outcome TEXT NOT NULL DEFAULT 'in_progress',
  selection_rationale TEXT,
  escalated_from TEXT,
  operator_override INTEGER NOT NULL DEFAULT 0,
  supervisor_id TEXT
);
CREATE INDEX IF NOT EXISTS idx_todo_attempts_issue ON todo_attempts(issue, attempt_id);
CREATE INDEX IF NOT EXISTS idx_todo_attempts_persona ON todo_attempts(persona_id, started_ms);
CREATE INDEX IF NOT EXISTS idx_todo_attempts_family ON todo_attempts(task_family, resolved_model);
CREATE INDEX IF NOT EXISTS idx_todo_attempts_track ON todo_attempts(task_family, track);
CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_attempts_run ON todo_attempts(run) WHERE run IS NOT NULL;
CREATE TABLE IF NOT EXISTS todo_attempt_models(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  attempt_id INTEGER NOT NULL REFERENCES todo_attempts(attempt_id) ON DELETE CASCADE,
  seq INTEGER NOT NULL,
  provider TEXT,
  resolved_model TEXT,
  model_version TEXT,
  reasoning_effort TEXT,
  started_ms INTEGER NOT NULL,
  ended_ms INTEGER,
  UNIQUE(attempt_id, seq)
);
CREATE TABLE IF NOT EXISTS todo_attempt_coins(
  tx_key TEXT PRIMARY KEY,
  issue INTEGER NOT NULL REFERENCES issues(id),
  attempt_id INTEGER REFERENCES todo_attempts(attempt_id),
  persona_id TEXT NOT NULL,
  persona_name TEXT,
  role TEXT NOT NULL,
  coins INTEGER NOT NULL,
  award_kind TEXT NOT NULL,
  reason TEXT NOT NULL,
  supervisor_id TEXT,
  event_seq INTEGER,
  recorded_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_todo_attempt_coins_issue ON todo_attempt_coins(issue);
CREATE INDEX IF NOT EXISTS idx_todo_attempt_coins_persona ON todo_attempt_coins(persona_id);";

pub(super) fn ensure_schema(j: &Journal) -> Result<()> {
    j.db.execute_batch(SCHEMA).map_err(failure)?;
    let mut stmt =
        j.db.prepare("PRAGMA table_info(todo_attempts)")
            .map_err(failure)?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(failure)?
        .filter_map(std::result::Result::ok)
        .collect();
    drop(stmt);
    for col in ["track", "language", "attempt_kind", "metrics_json"] {
        if !cols.iter().any(|c| c == col) {
            j.db.execute(
                &format!("ALTER TABLE todo_attempts ADD COLUMN {col} TEXT"),
                [],
            )
            .map_err(failure)?;
        }
    }
    Ok(())
}

pub(super) fn normalize_attempt_role(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "review" | "reviewer" | "supervisor_review" | "gate" => "reviewer",
        "supervisor" | "orchestrator" => "supervisor",
        _ => "implementer",
    }
}

pub(super) fn clean_opt(s: Option<&str>) -> Option<String> {
    s.map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn merge_metrics_json(prev: Option<&str>, next: Option<&Value>) -> Option<String> {
    let Some(n) = next.filter(|v| v.is_object()) else {
        return prev.map(str::to_string);
    };
    let mut base = prev
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    if let (Some(dst), Some(src)) = (base.as_object_mut(), n.as_object()) {
        for (k, v) in src {
            dst.insert(k.clone(), v.clone());
        }
    }
    Some(base.to_string())
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct AttemptRecordInput {
    pub attempt_id: Option<i64>,
    pub issue: i64,
    pub run: Option<i64>,
    pub external_key: Option<String>,
    pub persona_selector: Option<String>,
    pub role: Option<String>,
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
    pub metrics: Option<Value>,
    pub started_ms: Option<i64>,
    pub finished_ms: Option<i64>,
    pub retries: Option<i64>,
    pub review_findings: Option<i64>,
    pub rework_count: Option<i64>,
    pub outcome: Option<String>,
    pub selection_rationale: Option<String>,
    pub escalated_from: Option<String>,
    pub operator_override: Option<bool>,
}

pub(super) fn resolve_persona_identity_readonly(
    store_dir: Option<&Path>,
    selector: Option<&str>,
) -> (Option<String>, Option<String>) {
    let Some(sel) = clean_opt(selector) else {
        return (None, None);
    };
    #[cfg(feature = "ai")]
    if let Some(sdir) = store_dir.filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(Some(ps)) = crate::personas::store::PersonaStore::open_readonly(sdir) {
            if let Ok(Some(acct)) = ps.resolve(&sel) {
                let target_id = acct.consolidated_into.unwrap_or(acct.persona_id);
                if let Ok(Some(canon)) = ps.get_by_id(&target_id) {
                    return (Some(canon.persona_id), Some(canon.display_name));
                }
                return (Some(target_id), Some(acct.display_name));
            }
            if let Ok(Some(acct)) = ps.resolve_active_run(&sel) {
                return (Some(acct.persona_id), Some(acct.display_name));
            }
        }
    }
    if sel.starts_with("ag_") || sel.starts_with("persona_") {
        (Some(sel), None)
    } else {
        (None, Some(sel))
    }
}

pub(super) fn append_model_interval_if_changed(
    j: &Journal,
    attempt_id: i64,
    provider: Option<&str>,
    resolved_model: Option<&str>,
    model_version: Option<&str>,
    reasoning_effort: Option<&str>,
    ts_ms: i64,
) -> Result<bool> {
    let prov = clean_opt(provider);
    let model = clean_opt(resolved_model);
    let ver = clean_opt(model_version);
    let eff = clean_opt(reasoning_effort);
    if prov.is_none() && model.is_none() && ver.is_none() && eff.is_none() {
        return Ok(false);
    }
    type LastRow = (
        i64,
        i64,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let last: Option<LastRow> =
        j.db.query_row(
            "SELECT id, seq, provider, resolved_model, model_version, reasoning_effort
             FROM todo_attempt_models WHERE attempt_id=?1 ORDER BY seq DESC LIMIT 1",
            [attempt_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(failure)?;

    if let Some((row_id, seq, l_prov, l_mod, l_ver, l_eff)) = last {
        let model_changed = model.is_some() && l_mod.is_some() && model != l_mod;
        let prov_changed = prov.is_some() && l_prov.is_some() && prov != l_prov;
        let eff_changed = eff.is_some() && l_eff.is_some() && eff != l_eff;
        let ver_changed = ver.is_some() && l_ver.is_some() && ver != l_ver;
        if !model_changed && !prov_changed && !eff_changed && !ver_changed {
            j.db.execute(
                "UPDATE todo_attempt_models
                 SET provider=?1, resolved_model=?2, model_version=?3, reasoning_effort=?4
                 WHERE id=?5",
                params![
                    prov.or(l_prov),
                    model.or(l_mod),
                    ver.or(l_ver),
                    eff.or(l_eff),
                    row_id
                ],
            )
            .map_err(failure)?;
            return Ok(false);
        }
        j.db.execute(
            "UPDATE todo_attempt_models SET ended_ms=?1 WHERE id=?2 AND ended_ms IS NULL",
            params![ts_ms, row_id],
        )
        .map_err(failure)?;
        j.db.execute(
            "INSERT INTO todo_attempt_models(attempt_id,seq,provider,resolved_model,model_version,reasoning_effort,started_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![attempt_id, seq + 1, prov.or(l_prov), model.or(l_mod),
                ver.or_else(|| (!model_changed && !prov_changed).then_some(l_ver).flatten()),
                eff.or_else(|| (!model_changed && !prov_changed).then_some(l_eff).flatten()), ts_ms],
        )
        .map_err(failure)?;
        return Ok(true);
    }

    j.db.execute(
        "INSERT INTO todo_attempt_models(attempt_id,seq,provider,resolved_model,model_version,reasoning_effort,started_ms)
         VALUES(?1,1,?2,?3,?4,?5,?6)",
        params![attempt_id, prov, model, ver, eff, ts_ms],
    )
    .map_err(failure)?;
    Ok(true)
}

pub(super) fn upsert_attempt(
    j: &Journal,
    store_dir: Option<&Path>,
    inp: &AttemptRecordInput,
) -> Result<i64> {
    let summary = j.summary(inp.issue)?;
    let ext_key = clean_opt(inp.external_key.as_deref());
    let existing_id: Option<i64> = if let Some(aid) = inp.attempt_id {
        Some(aid)
    } else if let Some(ref ek) = ext_key {
        j.db.query_row(
            "SELECT attempt_id FROM todo_attempts WHERE external_key=?1",
            [ek],
            |r| r.get(0),
        )
        .optional()
        .map_err(failure)?
    } else if let Some(r) = inp.run {
        j.db.query_row(
            "SELECT attempt_id FROM todo_attempts WHERE run=?1",
            [r],
            |row| row.get(0),
        )
        .optional()
        .map_err(failure)?
    } else {
        None
    };

    if let Some(aid) = existing_id {
        let issue: Option<i64> =
            j.db.query_row(
                "SELECT issue FROM todo_attempts WHERE attempt_id=?",
                [aid],
                |r| r.get(0),
            )
            .optional()
            .map_err(failure)?;
        if issue != Some(inp.issue) {
            return Err(invalid("Attempt does not belong to the supplied issue."));
        }
    }
    if let Some(run) = inp.run {
        let issue: Option<i64> =
            j.db.query_row("SELECT issue FROM todo_runs WHERE run=?", [run], |r| {
                r.get(0)
            })
            .optional()
            .map_err(failure)?;
        if issue != Some(inp.issue) {
            return Err(invalid("Run does not belong to the supplied issue."));
        }
    }
    let ts = inp.started_ms.unwrap_or_else(now);
    let role = normalize_attempt_role(inp.role.as_deref().unwrap_or("implementer"));
    let (mut pid, mut pname) =
        resolve_persona_identity_readonly(store_dir, inp.persona_selector.as_deref());
    if existing_id.is_none() && pid.is_none() && pname.is_none() && role == "implementer" {
        if let Some(ass) = summary["assignee"].as_str() {
            let (p2, n2) = resolve_persona_identity_readonly(store_dir, Some(ass));
            pid = p2;
            pname = n2;
        }
    }

    let harness = clean_opt(inp.harness.as_deref());
    let res_model = clean_opt(inp.resolved_model.as_deref());
    let mod_ver = clean_opt(inp.model_version.as_deref());
    let effort = clean_opt(inp.reasoning_effort.as_deref());
    // A configured harness or model target cannot establish the actual provider.
    let provider = clean_opt(inp.provider.as_deref()).map(|s| s.to_ascii_lowercase());
    let (auto_fam, auto_comp) = routing::classify_issue_family_and_complexity(j, inp.issue, role);
    let task_family =
        clean_opt(inp.task_family.as_deref()).or_else(|| existing_id.is_none().then_some(auto_fam));
    let complexity =
        clean_opt(inp.complexity.as_deref()).or_else(|| existing_id.is_none().then_some(auto_comp));
    let track = clean_opt(inp.track.as_deref())
        .or_else(|| clean_opt(inp.language.as_deref()))
        .map(|s| s.to_ascii_lowercase());
    let language = clean_opt(inp.language.as_deref())
        .or_else(|| track.clone())
        .map(|s| s.to_ascii_lowercase());
    let attempt_kind = clean_opt(inp.attempt_kind.as_deref());
    let sup_id = supervisor_gate::ticket_supervisor_id(j, inp.issue)
        .ok()
        .flatten();

    let attempt_id = if let Some(aid) = existing_id {
        let prev_metrics: Option<String> =
            j.db.query_row(
                "SELECT metrics_json FROM todo_attempts WHERE attempt_id=?1",
                [aid],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let merged_metrics = merge_metrics_json(prev_metrics.as_deref(), inp.metrics.as_ref());
        j.db.execute(
            "UPDATE todo_attempts SET
               run=COALESCE(?1, run), external_key=COALESCE(?2, external_key),
               persona_id=COALESCE(?3, persona_id), persona_name=COALESCE(?4, persona_name),
               harness=COALESCE(?5, harness), provider=COALESCE(?6, provider),
               resolved_model=COALESCE(?7, resolved_model), model_version=COALESCE(?8, model_version),
               reasoning_effort=COALESCE(?9, reasoning_effort), task_family=COALESCE(?10, task_family),
               complexity=COALESCE(?11, complexity), track=COALESCE(?12, track),
               language=COALESCE(?13, language), attempt_kind=COALESCE(?14, attempt_kind),
               metrics_json=COALESCE(?15, metrics_json), finished_ms=COALESCE(?16, finished_ms),
               retries=COALESCE(?17, retries), review_findings=COALESCE(?18, review_findings),
               rework_count=COALESCE(?19, rework_count), outcome=COALESCE(?20, outcome),
               selection_rationale=COALESCE(?21, selection_rationale),
               escalated_from=COALESCE(?22, escalated_from),
               operator_override=CASE WHEN ?23 IS NOT NULL THEN ?23 ELSE operator_override END,
               supervisor_id=COALESCE(?24, supervisor_id),
               started_ms=COALESCE(?26, started_ms)
             WHERE attempt_id=?25",
            params![
                inp.run, ext_key, pid, pname, harness, provider, res_model, mod_ver, effort,
                task_family, complexity, track, language, attempt_kind, merged_metrics,
                inp.finished_ms, inp.retries, inp.review_findings, inp.rework_count,
                clean_opt(inp.outcome.as_deref()),
                clean_opt(inp.selection_rationale.as_deref()),
                clean_opt(inp.escalated_from.as_deref()),
                inp.operator_override.map(i64::from), sup_id, aid, inp.started_ms,
            ],
        )
        .map_err(failure)?;
        aid
    } else {
        let outcome = clean_opt(inp.outcome.as_deref()).unwrap_or_else(|| "in_progress".into());
        let init_metrics = merge_metrics_json(None, inp.metrics.as_ref());
        j.db.execute(
            "INSERT INTO todo_attempts(
               issue,run,external_key,persona_id,persona_name,role,harness,provider,
               resolved_model,model_version,reasoning_effort,task_family,complexity,
               track,language,attempt_kind,metrics_json,
               started_ms,finished_ms,retries,review_findings,rework_count,outcome,
               selection_rationale,escalated_from,operator_override,supervisor_id
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27)",
            params![
                inp.issue, inp.run, ext_key, pid, pname, role, harness, provider, res_model,
                mod_ver, effort, task_family, complexity, track, language, attempt_kind, init_metrics,
                ts, inp.finished_ms, inp.retries.unwrap_or(0), inp.review_findings.unwrap_or(0),
                inp.rework_count.unwrap_or(0), outcome,
                clean_opt(inp.selection_rationale.as_deref()),
                clean_opt(inp.escalated_from.as_deref()),
                i64::from(inp.operator_override.unwrap_or(false)), sup_id,
            ],
        )
        .map_err(failure)?;
        j.db.last_insert_rowid()
    };

    append_model_interval_if_changed(
        j,
        attempt_id,
        provider.as_deref(),
        res_model.as_deref(),
        mod_ver.as_deref(),
        effort.as_deref(),
        inp.finished_ms.unwrap_or(ts),
    )?;
    if let Some(fin) = inp.finished_ms {
        j.db.execute(
            "UPDATE todo_attempt_models SET ended_ms=?1 WHERE attempt_id=?2 AND ended_ms IS NULL",
            params![fin, attempt_id],
        )
        .map_err(failure)?;
    }
    Ok(attempt_id)
}
