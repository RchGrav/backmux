//! Acceptance evidence is scoped to the current delivery, independently of coin credit.
use super::*;
use crate::personas::store::PersonaStore;

/// Resolve a bound local delivery before taking the journal write lock. An explicit
/// old revision cannot override the current workspace HEAD when accepting Done.
pub(super) fn prepare(path: &Path, x: &mut Value, project: Option<&Path>) -> Result<()> {
    let done = x["state"]
        .as_str()
        .and_then(state_norm::normalize_todo_state)
        == Some("Done")
        && x["unscored"] != true;
    let reviewing = x.get("review_score").is_some();
    if x["id"].as_i64().is_none() || (!done && (!reviewing || x.get("submission_rev").is_some())) {
        return Ok(());
    }
    let bound: Option<(Option<String>, String)> = {
        let j = open(path, false)?;
        j.db.query_row(
            "SELECT r.workspace,COALESCE(b.host,'') FROM todo_runs r
             LEFT JOIN todo_bindings b USING(run) WHERE r.issue=?1 AND r.role='implementation'
             ORDER BY r.run DESC LIMIT 1",
            [x["id"].as_i64()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(failure)?
    };
    // A remote path belongs to its host; never accidentally resolve it locally.
    if bound.as_ref().is_some_and(|(_, host)| !host.is_empty()) {
        return Ok(());
    }
    let workspace = bound.as_ref().and_then(|(path, _)| path.as_deref());
    // An explicit bundle digest is authoritative when no local workspace is bound.
    let root = workspace
        .map(Path::new)
        .or(if reviewing && x.get("submission_rev").is_none() {
            project
        } else {
            None
        });
    let Some(root) = root else {
        return Ok(());
    };
    let revision = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned());
    if let Some(revision) = revision {
        if done
            && x["submission_rev"]
                .as_str()
                .is_some_and(|requested| requested != revision)
        {
            return Err(required("The supplied revision differs from the bound workspace HEAD. Review the current delivery before Done."));
        }
        x["submission_rev"] = json!(revision);
    } else if done && workspace.is_some() {
        return Err(required("Cannot verify the bound local workspace HEAD. Restore the workspace and review its current delivery before Done."));
    }
    Ok(())
}

type Order = (i64, String, i64, String);
struct Evidence {
    order: Order,
    revision: String,
    payload: Value,
}

fn evidence(row: &rusqlite::Row<'_>) -> rusqlite::Result<Evidence> {
    let raw: String = row.get(5)?;
    let payload = serde_json::from_str(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Evidence {
        order: (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?),
        revision: row.get(4)?,
        payload,
    })
}

const COLUMNS: &str =
    "h.ts_ms,h.origin_store_id,h.origin_seq,h.review_uid,h.submission_rev,h.payload";
const TRUSTED: &str =
    "((o.kind='review' AND o.delivered>=0) OR (o.kind='remote_review' AND o.delivered=1))";

fn latest_query() -> String {
    format!(
        "SELECT {COLUMNS} FROM todo_honor_reviews h JOIN todo_honor_outbox o ON o.uid=h.review_uid
        WHERE h.issue=?1 AND h.attempt_epoch=?2 AND h.target_root_id=?3 AND {TRUSTED}
        ORDER BY h.ts_ms DESC,h.origin_store_id DESC,h.origin_seq DESC,h.review_uid DESC LIMIT 1"
    )
}

fn revision_query() -> String {
    // The legacy score-range index sorts the entire attempt. This partial index
    // directly seeks the requested delivery in canonical review order.
    format!("SELECT {COLUMNS} FROM todo_honor_reviews h INDEXED BY todo_honor_pass JOIN todo_honor_outbox o ON o.uid=h.review_uid
        WHERE h.issue=?1 AND h.attempt_epoch=?2 AND h.target_root_id=?3 AND h.submission_rev=?4
        AND h.score>=3 AND {TRUSTED} ORDER BY h.ts_ms,h.origin_store_id,h.origin_seq,h.review_uid LIMIT 1")
}

fn revocation_query() -> String {
    // Revocation is an artifact fact, not a coin-award winner. The expression
    // index excludes noncausal failures and changes atomically with repaired rows.
    format!("SELECT h.payload FROM todo_honor_reviews h INDEXED BY todo_honor_revocation
        JOIN todo_honor_outbox o ON o.uid=h.review_uid WHERE h.score<3
        AND json_extract(h.payload,'$.invalidates_review_uid') IS NOT NULL
        AND json_extract(h.payload,'$.invalidates_review_uid')=?1 AND h.issue=?2
        AND h.attempt_epoch=?3 AND h.target_root_id=?4 AND h.submission_rev=?5 AND h.origin_ticket_id=?6
        AND json_extract(h.payload,'$.invalidation_authority') IN ('operator','supervisor') AND {TRUSTED}")
}

/// Each probe uses a ticket/epoch/root index. Consolidation only visits the root's
/// indexed family, and no other tickets or older epochs are decoded or traversed.
pub(super) fn pass(
    j: &Journal,
    id: i64,
    root: &str,
    personas: &PersonaStore,
    x: &Value,
) -> Result<Value> {
    let mut q = personas
        .db
        .prepare(
            "WITH RECURSIVE family(id) AS (SELECT ?1 UNION ALL SELECT p.persona_id
         FROM personas p JOIN family f ON p.consolidated_into=f.id) SELECT id FROM family",
        )
        .map_err(failure)?;
    let roots = q
        .query_map([root], |r| r.get::<_, String>(0))
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure)?;
    let epoch = honor_store::epoch(j, id)?;
    let mut latest: Option<Evidence> = None;
    let sql = latest_query();
    let mut q = j.db.prepare(&sql).map_err(failure)?;
    for root in &roots {
        if let Some(row) = q
            .query_row(params![id, epoch, root], evidence)
            .optional()
            .map_err(failure)?
        {
            if latest.as_ref().is_none_or(|prior| row.order > prior.order) {
                latest = Some(row);
            }
        }
    }
    let latest = latest
        .ok_or_else(|| required("Record a passing review of the current delivery before Done."))?;
    if x["submission_rev"]
        .as_str()
        .is_some_and(|rev| rev != latest.revision)
    {
        return Err(required("The current delivery does not match the latest authenticated review. Review the current revision before Done."));
    }
    let mut pass: Option<Evidence> = None;
    let sql = revision_query();
    let mut q = j.db.prepare(&sql).map_err(failure)?;
    for root in &roots {
        if let Some(row) = q
            .query_row(params![id, epoch, root, latest.revision], evidence)
            .optional()
            .map_err(failure)?
        {
            if pass.as_ref().is_none_or(|prior| row.order < prior.order) {
                pass = Some(row);
            }
        }
    }
    let pass = pass.ok_or_else(|| {
        required(
            "The current delivery has no passing review. Review the repaired revision before Done.",
        )
    })?;
    let sql = revocation_query();
    let mut q = j.db.prepare(&sql).map_err(failure)?;
    for root in &roots {
        let candidates = q
            .query_map(
                params![
                    pass.order.3,
                    id,
                    epoch,
                    root,
                    pass.revision,
                    pass.payload["origin_ticket_id"].as_str()
                ],
                |r| r.get::<_, String>(0),
            )
            .map_err(failure)?;
        for candidate in candidates {
            let payload: Value = serde_json::from_str(&candidate.map_err(failure)?)
                .map_err(|_| invalid("Invalid stored review."))?;
            // Delivered legacy evidence may predate the canonical supervisor check.
            // Use the ledger's validator even before an inline review is ingested.
            if personas
                .invalidation_authority(&payload, payload["score"].as_i64().unwrap_or(5))
                .ok()
                .flatten()
                .is_some()
            {
                return Err(required("The passing review was invalidated by an authenticated defect finding. Review the repaired revision before Done."));
            }
        }
    }
    Ok(pass.payload)
}

fn required(message: &str) -> Reply {
    Reply::fail("passing_review_required", &format!("{message} Use `backmux todo review <id> --score <0..5> --note <summary>`. Human operators may explicitly use --unscored for administrative work."), "todo.update")
}

#[cfg(test)]
#[path = "honor_delivery_tests.rs"]
mod tests;
