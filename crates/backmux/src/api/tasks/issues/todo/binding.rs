//! Ticket attempts bind to a persistent process without owning its lifetime.
pub(super) use super::binding_measurements::{
    prepare as prepare_measurements, record as record_measurements,
};
use super::*;

type BindingIdentity = (
    Option<String>,
    String,
    Option<i64>,
    Option<i64>,
    Option<String>,
);

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_bindings(
 run INTEGER PRIMARY KEY REFERENCES todo_runs(run),
 external_key TEXT UNIQUE, proc_id TEXT, host TEXT NOT NULL DEFAULT '',
 start_ns INTEGER, end_ns INTEGER, recording_missing TEXT, persistent INTEGER NOT NULL DEFAULT 0,
 telemetry_id INTEGER REFERENCES todo_telemetry(id));
CREATE UNIQUE INDEX IF NOT EXISTS todo_binding_active_process
 ON todo_bindings(host,proc_id) WHERE proc_id IS NOT NULL AND end_ns IS NULL;
";

/// Format 6 timestamps use a realtime origin plus monotonic elapsed time.
/// Keep nanosecond boundaries separate from the journal's wall-clock milliseconds.
pub(super) fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(i64::MAX as u128) as i64
}

pub(super) fn ensure_schema(j: &Journal) -> Result<()> {
    j.db.execute_batch(SCHEMA).map_err(failure)?;
    let exists: bool =
        j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('todo_usage') WHERE name='cache_read')",
            [],
            |r| r.get(0),
        )
        .map_err(failure)?;
    if !exists {
        j.db.execute("ALTER TABLE todo_usage ADD COLUMN cache_read INTEGER", [])
            .map_err(failure)?;
    }
    Ok(())
}

pub(super) fn handle(r: &Runner<'_>, path: &Path, x: &Value) -> Result<Value> {
    let actor = r.participant()?;
    if r.operation
        .is_some_and(|op| !op.admit_effect("todo.bind_run"))
    {
        return Err(Reply::fail(
            "cancelled",
            "Attempt binding cancelled.",
            "todo.bind_run",
        ));
    }
    let mut args = x.clone();
    prepare_measurements(path, &mut args)?;
    let j = open(path, true)?;
    let existing = args["run"].as_i64().is_some()
        || args["external_key"].as_str().is_some_and(|key| {
            j.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM todo_bindings WHERE external_key=?)",
                [key],
                |row| row.get::<_, bool>(0),
            )
            .unwrap_or(false)
        });
    if !existing && args.get("persona").is_none() && args.get("persona_id").is_none() {
        args["persona"] = actor["persona_id"].clone();
    }
    let out = j.transaction(|| bind(&j, Some(&r.config.store_dir), &args))?;
    auto_replicate::notify_local_commit();
    Ok(out)
}

fn checked_time(x: &Value, key: &str) -> Result<Option<i64>> {
    match x.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .filter(|n| *n >= 0)
            .map(Some)
            .ok_or_else(|| invalid(&format!("{key} must be a nonnegative integer."))),
    }
}

pub(super) fn validate_workspace(workspace: &str, remote: bool) -> Result<()> {
    let path = Path::new(workspace);
    if !path.is_absolute()
        || path
            .components()
            .any(|p| p == std::path::Component::ParentDir)
    {
        return Err(invalid(
            "Workspace must be an absolute worktree path without '..'.",
        ));
    }
    // Remote paths belong to the selected peer, not this machine's filesystem.
    if !remote {
        let output = std::process::Command::new("git")
            .args(["-C", workspace, "rev-parse", "--is-inside-work-tree"])
            .output()
            .map_err(|_| invalid("Cannot inspect the workspace worktree."))?;
        if !output.status.success() || output.stdout != b"true\n" {
            return Err(invalid("Workspace must be an existing Git worktree."));
        }
    }
    Ok(())
}

/// Shared accounting path for native, interactive, and imported attempts.
/// The caller owns the SQLite transaction. Token values are cumulative *within
/// this attempt*, never process-session totals. Missing measurements stay null.
pub(super) fn bind(j: &Journal, store: Option<&Path>, x: &Value) -> Result<Value> {
    let issue = x["id"]
        .as_i64()
        .or_else(|| x["issue_id"].as_i64())
        .or_else(|| {
            x["run"].as_i64().and_then(|r| {
                j.db.query_row("SELECT issue FROM todo_runs WHERE run=?", [r], |row| {
                    row.get(0)
                })
                .ok()
            })
        })
        .ok_or_else(|| invalid("Supply a ticket id or existing run."))?;
    let summary = j.summary(issue)?;
    let mut run = x["run"].as_i64();
    if run.is_none() {
        if let Some(key) = x["external_key"].as_str() {
            run =
                j.db.query_row(
                    "SELECT run FROM todo_bindings WHERE external_key=?",
                    [key],
                    |r| r.get(0),
                )
                .optional()
                .map_err(failure)?;
        }
    }
    let old: Option<BindingIdentity> = run.map(|run| {
        j.db.query_row("SELECT proc_id,host,start_ns,end_ns,recording_missing FROM todo_bindings WHERE run=?", [run],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional().map_err(failure)
    }).transpose()?.flatten();
    let proc_id = x["proc_id"]
        .as_str()
        .or_else(|| old.as_ref().and_then(|o| o.0.as_deref()));
    let host = x["host"]
        .as_str()
        .or_else(|| old.as_ref().map(|o| o.1.as_str()))
        .unwrap_or("");
    let missing = x["recording_missing"]
        .as_str()
        .or_else(|| old.as_ref().and_then(|o| o.4.as_deref()));
    if proc_id.is_some_and(|p| p.is_empty() || p.contains(['@', '/', '\n'])) {
        return Err(invalid(
            "Specify a process record id without path or interval syntax.",
        ));
    }
    if proc_id.is_none() && missing.is_none() {
        return Err(invalid(
            "Supply proc_id or an explicit recording_missing reason.",
        ));
    }
    let start = checked_time(x, "start_ns")?.or_else(|| old.as_ref().and_then(|o| o.2));
    let end = checked_time(x, "end_ns")?.or_else(|| old.as_ref().and_then(|o| o.3));
    if proc_id.is_some() && missing.is_none() && start.is_none() {
        return Err(invalid("Supply the recording interval start_ns."));
    }
    if let Some((old_proc, old_host, old_start, old_end, old_missing)) = &old {
        if old_proc.as_deref() != proc_id
            || old_host != host
            || *old_start != start
            || old_missing.as_deref() != missing
            || old_end.is_some_and(|n| Some(n) != end)
        {
            return Err(invalid(
                "A bound process and interval cannot be reassigned; create another attempt.",
            ));
        }
    }
    if start.zip(end).is_some_and(|(a, b)| b < a) {
        return Err(invalid("end_ns must be at or after start_ns."));
    }
    let prior_run: Option<(i64, Option<i64>, String)> = run
        .map(|r| {
            j.db.query_row(
                "SELECT started_ms,finished_ms,status FROM todo_runs WHERE run=?",
                [r],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(failure)
        })
        .transpose()?
        .flatten();
    let started_ms = checked_time(x, "started_ms")?
        .or_else(|| prior_run.as_ref().map(|r| r.0))
        .unwrap_or_else(|| start.map(|n| n / 1_000_000).unwrap_or_else(now));
    let finished_ms = checked_time(x, "finished_ms")?
        .or_else(|| end.map(|n| n / 1_000_000))
        .or_else(|| prior_run.as_ref().and_then(|r| r.1));
    if finished_ms.is_some_and(|n| n < started_ms) {
        return Err(invalid("finished_ms must be at or after started_ms."));
    }
    if let Some(workspace) = x["workspace"].as_str() {
        validate_workspace(workspace, true)?;
    }
    let status = x["status"].as_str().unwrap_or_else(|| {
        if prior_run.as_ref().is_some_and(|r| r.2 != "running") || finished_ms.is_none() {
            prior_run
                .as_ref()
                .map(|r| r.2.as_str())
                .unwrap_or("running")
        } else {
            "handoff"
        }
    });
    // Metadata-only reports preserve supervisor-owned continuation/retry states.
    if x.get("status").is_some()
        && !matches!(
            status,
            "running" | "handoff" | "failed" | "stopped" | "blocked" | "done"
        )
    {
        return Err(invalid("Unsupported attempt status."));
    }
    if status == "running" && (end.is_some() || finished_ms.is_some()) {
        return Err(invalid(
            "A finished attempt cannot be reopened; create another attempt.",
        ));
    }
    if status != "running" && proc_id.is_some() && end.is_none() {
        return Err(invalid("Closing a recorded attempt requires end_ns."));
    }
    if let Some(existing) = run {
        let found: Option<i64> =
            j.db.query_row("SELECT issue FROM todo_runs WHERE run=?", [existing], |r| {
                r.get(0)
            })
            .optional()
            .map_err(failure)?;
        if found != Some(issue) {
            return Err(invalid("Run does not belong to this ticket."));
        }
    } else {
        j.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms)
            VALUES(?1,?2,?3,?4,?5,(SELECT COALESCE(MAX(attempt),0)+1 FROM todo_runs WHERE issue=?1),?6,?7)",
            params![issue,summary["revision"].as_i64().unwrap_or(0),x["owner"].as_str().unwrap_or("interactive"),
                x["role"].as_str().unwrap_or("implementation"),x["harness"].as_str().unwrap_or("native"),status,started_ms]).map_err(failure)?;
        run = Some(j.db.last_insert_rowid());
    }
    let run = run.unwrap();
    if let Some(proc_id) = proc_id {
        let overlap: bool = j.db.query_row("SELECT EXISTS(SELECT 1 FROM todo_bindings WHERE run<>?1 AND proc_id=?2 AND host=?3
            AND COALESCE(end_ns,9223372036854775807)>?4 AND COALESCE(?5,9223372036854775807)>COALESCE(start_ns,0))",
            params![run,proc_id,host,start.unwrap_or(0),end],|r| r.get(0)).map_err(failure)?;
        if overlap {
            return Err(invalid(
                "This process is already bound to an overlapping attempt.",
            ));
        }
    }
    j.db.execute("INSERT INTO todo_bindings(run,external_key,proc_id,host,start_ns,end_ns,recording_missing,persistent)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8) ON CONFLICT(run) DO UPDATE SET end_ns=excluded.end_ns",
        params![run,x["external_key"].as_str(),proc_id,host,start,end,missing,x["persistent"].as_bool().unwrap_or(false)]).map_err(failure)?;
    let session = proc_id
        .zip(start)
        .filter(|_| missing.is_none())
        .map(|(p, s)| {
            format!(
                "recording:{p}@{s}..{}",
                end.map(|n| n.to_string()).unwrap_or_default()
            )
        });
    let mut execution: Value =
        j.db.query_row("SELECT execution FROM todo_runs WHERE run=?", [run], |r| {
            r.get::<_, Option<String>>(0)
        })
        .map_err(failure)?
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| json!({}));
    if let Some(p) = proc_id {
        execution["process"] = json!(p);
    }
    if !host.is_empty() {
        execution["host"] = json!(host);
    }
    j.db.execute(
        "UPDATE todo_runs SET session=?1,execution=?2,workspace=COALESCE(?3,workspace),status=?4,
        started_ms=?5,finished_ms=COALESCE(?6,finished_ms) WHERE run=?7",
        params![
            session,
            execution.to_string(),
            x["workspace"].as_str(),
            status,
            started_ms,
            finished_ms,
            run
        ],
    )
    .map_err(failure)?;
    let attempt_id =
        super::binding_accounting::record(j, store, issue, run, started_ms, finished_ms, x)?;
    Ok(
        json!({"run":run,"issue_id":issue,"attempt_id":attempt_id,"session":session,"proc_id":proc_id,
        "host":host,"start_ns":start,"end_ns":end,"recording_missing":missing}),
    )
}

pub(super) fn finish(j: &Journal, run: i64, end_ns: i64) -> Result<()> {
    let row =
        j.db.query_row(
            "SELECT proc_id,start_ns,end_ns FROM todo_bindings WHERE run=?",
            [run],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(failure)?;
    if let Some((proc_id, start, previous_end)) = row {
        let end = previous_end.unwrap_or_else(|| end_ns.max(start.unwrap_or(0)));
        j.db.execute(
            "UPDATE todo_bindings SET end_ns=?1 WHERE run=?2 AND end_ns IS NULL",
            params![end, run],
        )
        .map_err(failure)?;
        if let Some((proc_id, start)) = proc_id.zip(start) {
            j.db.execute(
                "UPDATE todo_runs SET session=?1 WHERE run=?2",
                params![format!("recording:{proc_id}@{start}..{end}"), run],
            )
            .map_err(failure)?;
        }
    }
    Ok(())
}

/// Only interactive dispatch borrows a process whose lifetime belongs to its user.
pub(super) fn persistent(j: &Journal, run: i64) -> Result<bool> {
    j.db.query_row(
        "SELECT persistent FROM todo_bindings WHERE run=?",
        [run],
        |r| r.get(0),
    )
    .optional()
    .map(|v| v.unwrap_or(false))
    .map_err(failure)
}

pub(super) fn details(j: &Journal, run: i64) -> Result<Value> {
    j.db.query_row(
        "SELECT b.proc_id,b.host,b.start_ns,b.end_ns,b.recording_missing,b.persistent,
            a.persona_name,a.metrics_json,a.outcome,a.review_findings,
            (SELECT COALESCE(SUM(coins),0) FROM todo_attempt_coins c WHERE c.attempt_id=a.attempt_id)
         FROM todo_bindings b LEFT JOIN todo_attempts a USING(run) WHERE b.run=?",[run],|r|{
            let metrics: Option<String> = r.get(7)?;
            Ok(json!({"proc_id":r.get::<_,Option<String>>(0)?,"host":r.get::<_,String>(1)?,
                "start_ns":r.get::<_,Option<i64>>(2)?,"end_ns":r.get::<_,Option<i64>>(3)?,
                "recording_missing":r.get::<_,Option<String>>(4)?,"persistent":r.get::<_,bool>(5)?,
                "persona_name":r.get::<_,Option<String>>(6)?,
                "metrics":metrics.and_then(|s|serde_json::from_str::<Value>(&s).ok()),
                "outcome":r.get::<_,Option<String>>(8)?,"findings_count":r.get::<_,Option<i64>>(9)?,
                "coins":r.get::<_,i64>(10)?}))
        }).optional().map(|v|v.unwrap_or_default()).map_err(failure)
}
