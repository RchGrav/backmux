//! Git evidence collection runs before the caller starts a journal transaction.
use super::*;

/// Enrich bind/finish arguments outside a journal write transaction. Existing
/// measurements, including explicit zero LOC, take precedence over collection.
pub(super) fn prepare(path: &Path, x: &mut Value) -> Result<()> {
    type Evidence = (Option<String>, Option<String>, Option<String>, Option<i64>);
    let old: Option<Evidence> = if let Some(run) = x["run"].as_i64() {
        let j = open(path, false)?;
        j.db.query_row(
            "SELECT r.workspace,a.metrics_json,b.host,r.finished_ms FROM todo_runs r LEFT JOIN todo_attempts a USING(run)
             LEFT JOIN todo_bindings b USING(run) WHERE r.run=?",[run],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
            .optional().map_err(failure)?
    } else {
        None
    };
    // The Journal (including its sidecar flock) is dropped before Git starts.
    let host = x["host"]
        .as_str()
        .or_else(|| old.as_ref().and_then(|r| r.2.as_deref()))
        .unwrap_or("");
    if let Some(workspace) = x["workspace"].as_str() {
        binding::validate_workspace(workspace, !host.is_empty())?;
    }
    if !host.is_empty() {
        return Ok(());
    }
    let workspace = x["workspace"]
        .as_str()
        .or_else(|| old.as_ref().and_then(|r| r.0.as_deref()));
    let Some(workspace) = workspace else {
        return Ok(());
    };
    let workspace = PathBuf::from(workspace);
    let prior: Value = old
        .as_ref()
        .and_then(|r| r.1.as_deref())
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_default();
    let closing = old.as_ref().is_some_and(|r| r.3.is_some())
        || x.get("end_ns").is_some()
        || x.get("finished_ms").is_some()
        || x["status"].as_str().is_some_and(|s| s != "running");
    // A late usage/review update must not charge subsequent work to a closed
    // attempt. Its finalized measurements remain unchanged unless supplied.
    if old.as_ref().is_some_and(|r| r.3.is_some()) {
        return Ok(());
    }
    if closing {
        if let Ok(baseline) = serde_json::from_value(prior["loc_baseline"].clone()) {
            if x.get("loc_added").is_none() || x.get("loc_removed").is_none() {
                if let Some(delta) = attempt_loc::measure(&workspace, &baseline) {
                    if x.get("loc_added").is_none() {
                        x["loc_added"] = json!(delta.added);
                    }
                    if x.get("loc_removed").is_none() {
                        x["loc_removed"] = json!(delta.removed);
                    }
                }
            }
        }
    } else if prior.get("loc_baseline").is_none() {
        if let Some(baseline) = attempt_loc::capture(&workspace) {
            if !x["metrics"].is_object() {
                x["metrics"] = json!({});
            }
            x["metrics"]["loc_baseline"] = serde_json::to_value(baseline)
                .map_err(|_| invalid("Cannot encode LOC baseline."))?;
        }
    }
    Ok(())
}

/// Persist collected evidence alongside completion without rebinding identity.
pub(super) fn record(j: &Journal, run: i64, x: &Value) -> Result<()> {
    let (issue, started): (i64, i64) =
        j.db.query_row(
            "SELECT issue,started_ms FROM todo_runs WHERE run=?",
            [run],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(failure)?;
    let finished = x["finished_ms"]
        .as_i64()
        .or_else(|| x["end_ns"].as_i64().map(|n| n / 1_000_000));
    binding_accounting::record(j, None, issue, run, started, finished, x)?;
    Ok(())
}
