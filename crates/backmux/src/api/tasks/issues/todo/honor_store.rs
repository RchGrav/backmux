//! Immutable review journal and indexed, recoverable two-database delivery.
use super::*;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_honor_origins(
 issue INTEGER PRIMARY KEY REFERENCES issues(id), origin_ticket_id TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS todo_honor_epochs(
 issue INTEGER PRIMARY KEY REFERENCES issues(id), epoch INTEGER NOT NULL DEFAULT 0
 CHECK(epoch BETWEEN 0 AND 4294967295));
CREATE TABLE IF NOT EXISTS todo_honor_reviews(
 review_uid TEXT PRIMARY KEY, issue INTEGER NOT NULL REFERENCES issues(id),
 origin_ticket_id TEXT NOT NULL, attempt_epoch INTEGER NOT NULL, target_root_id TEXT NOT NULL,
 submission_rev TEXT NOT NULL, score INTEGER NOT NULL CHECK(score BETWEEN 0 AND 5),
 ts_ms INTEGER NOT NULL, origin_store_id TEXT NOT NULL, origin_seq INTEGER NOT NULL,
 payload TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS todo_honor_issue ON todo_honor_reviews(issue,attempt_epoch,score);
CREATE INDEX IF NOT EXISTS todo_honor_delivery ON todo_honor_reviews
 (issue,attempt_epoch,target_root_id,ts_ms,origin_store_id,origin_seq,review_uid);
CREATE INDEX IF NOT EXISTS todo_honor_pass ON todo_honor_reviews
 (issue,attempt_epoch,target_root_id,submission_rev,ts_ms,origin_store_id,origin_seq,review_uid) WHERE score>=3;
DROP INDEX IF EXISTS todo_honor_failure;
CREATE INDEX IF NOT EXISTS todo_honor_revocation ON todo_honor_reviews
 (json_extract(payload,'$.invalidates_review_uid'),issue,attempt_epoch,target_root_id,submission_rev,origin_ticket_id)
 WHERE score<3 AND json_extract(payload,'$.invalidates_review_uid') IS NOT NULL;
CREATE INDEX IF NOT EXISTS todo_delivery_workspace ON todo_runs(issue,role,run);
CREATE INDEX IF NOT EXISTS todo_honor_positive_credit ON todo_attempt_coins(tx_key) WHERE award_kind='formal_review' AND coins>0;
CREATE TABLE IF NOT EXISTS todo_honor_telemetry(review_uid TEXT PRIMARY KEY, telemetry_id INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS todo_honor_quarantine(uid TEXT PRIMARY KEY,kind TEXT NOT NULL,payload TEXT NOT NULL,reason TEXT NOT NULL,recorded_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS todo_honor_outbox(
 uid TEXT PRIMARY KEY, kind TEXT NOT NULL, payload TEXT NOT NULL,
 delivered INTEGER NOT NULL DEFAULT 0);
CREATE INDEX IF NOT EXISTS todo_honor_pending ON todo_honor_outbox(uid) WHERE delivered=0;
CREATE TABLE IF NOT EXISTS todo_review_assignments(
 issue INTEGER NOT NULL REFERENCES issues(id), reviewer_id TEXT NOT NULL,
 active INTEGER NOT NULL DEFAULT 1, PRIMARY KEY(issue,reviewer_id));
CREATE INDEX IF NOT EXISTS todo_origin_map_local ON todo_sync_issue_map(local_issue,origin_store_id);
CREATE INDEX IF NOT EXISTS todo_origin_create ON issue_events(issue,action,seq);
";

pub(super) fn store_dir(j: &Journal) -> Option<&Path> {
    let db = Path::new(j.db.path()?);
    (db.parent()?.file_name()? == "tasks")
        .then(|| db.parent()?.parent())
        .flatten()
}

pub(super) fn origin(j: &Journal, id: i64) -> Result<String> {
    if let Some(v) =
        j.db.query_row(
            "SELECT origin_ticket_id FROM todo_honor_origins WHERE issue=?1",
            [id],
            |r| r.get(0),
        )
        .optional()
        .map_err(failure)?
    {
        return Ok(v);
    }
    let sid: String = j.db.query_row(
        "SELECT origin_store_id FROM issue_events WHERE issue=?1 AND action='create' ORDER BY seq LIMIT 1",
        [id], |r| r.get(0)
    ).optional().map_err(failure)?.unwrap_or(replicate::local_store_id(j)?);
    let original: i64 = j.db.query_row(
        "SELECT origin_issue FROM todo_sync_issue_map WHERE local_issue=?1 AND origin_store_id=?2 ORDER BY origin_issue LIMIT 1",
        params![id,sid], |r| r.get(0)
    ).optional().map_err(failure)?.unwrap_or(id);
    Ok(format!("{sid}:{original}"))
}

pub(super) fn epoch(j: &Journal, id: i64) -> Result<u32> {
    j.db.query_row(
        "SELECT epoch FROM todo_honor_epochs WHERE issue=?1",
        [id],
        |r| r.get(0),
    )
    .optional()
    .map_err(failure)
    .map(|v| v.unwrap_or(0))
}

pub(super) fn event(
    j: &Journal,
    id: i64,
    action: &str,
    actor: &Value,
    payload: &Value,
) -> Result<i64> {
    j.db.execute(
        "INSERT INTO issue_events(issue,time_ms,actor,action,state,revision,note)
         SELECT id,?2,?3,?4,state,revision,?5 FROM issues WHERE id=?1",
        params![id, now(), actor.to_string(), action, payload.to_string()],
    )
    .map_err(failure)?;
    Ok(j.db.last_insert_rowid())
}

pub(super) fn enqueue(j: &Journal, kind: &str, uid: &str, payload: &Value) -> Result<()> {
    j.db.execute(
        "INSERT OR IGNORE INTO todo_honor_outbox(uid,kind,payload) VALUES(?1,?2,?3)",
        params![uid, kind, payload.to_string()],
    )
    .map_err(failure)?;
    Ok(())
}

pub(super) fn save_review(j: &Journal, id: i64, payload: &Value, remote: bool) -> Result<()> {
    let uid = payload["review_uid"]
        .as_str()
        .ok_or_else(|| invalid("Review has no identity."))?;
    j.db.execute(
        "INSERT OR IGNORE INTO todo_honor_reviews(review_uid,issue,origin_ticket_id,attempt_epoch,
         target_root_id,submission_rev,score,ts_ms,origin_store_id,origin_seq,payload)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            uid,
            id,
            payload["origin_ticket_id"].as_str(),
            payload["attempt_epoch"].as_u64(),
            payload["target_root_id"].as_str(),
            payload["submission_rev"].as_str(),
            payload["score"].as_u64(),
            payload["ts_ms"].as_i64(),
            payload["origin_store_id"].as_str(),
            payload["origin_seq"].as_i64(),
            payload.to_string()
        ],
    )
    .map_err(failure)?;
    enqueue(
        j,
        if remote { "remote_review" } else { "review" },
        uid,
        payload,
    )
}

/// Only pending rows are visited; unchanged journals perform one indexed empty probe.
pub(super) fn reconcile(j: &Journal) -> Result<()> {
    let mut after = String::new();
    loop {
        let pending = {
            let mut stmt=j.db.prepare("SELECT uid,kind,payload FROM todo_honor_outbox WHERE delivered=0 AND uid>?1 ORDER BY uid LIMIT 128").map_err(failure)?;
            let rows = stmt
                .query_map([&after], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(failure)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(failure)?
        };
        if pending.is_empty() {
            return Ok(());
        }
        for (uid, kind, raw) in pending {
            after = uid.clone();
            let mut payload: Value = serde_json::from_str(&raw)
                .map_err(|_| invalid("Invalid honor journal payload."))?;
            let store = store_dir(j)
                .ok_or_else(|| invalid("Honor reconciliation requires a project store."))?;
            let result = if let Some(remote_kind) = kind.strip_prefix("remote_") {
                match crate::personas::honor::replicated_todo_receipt(store, &payload, remote_kind)
                {
                    Ok(Some(receipt)) if receipt.get("rejected_reason").is_some() => {
                        let Some(repaired) =
                            honor_recovery::repair(j, &uid, remote_kind, &payload, &receipt)?
                        else {
                            continue;
                        };
                        payload = repaired;
                        match crate::personas::honor::replicated_todo_receipt(
                            store,
                            &payload,
                            remote_kind,
                        ) {
                            Ok(Some(receipt)) => Ok(receipt),
                            Ok(None) => continue,
                            Err(err) => Err(err),
                        }
                    }
                    Ok(Some(receipt)) => Ok(receipt),
                    Ok(None) => continue,
                    Err(err) => Err(err),
                }
            } else if kind == "review" {
                crate::personas::honor::record_todo_review(store, &payload)
            } else {
                crate::personas::honor::record_todo_completion(store, &payload)
            };
            let receipt = result.map_err(|e| {
                Reply::fail(
                    "review_reconciliation_pending",
                    &format!("Review is recorded; ledger reconciliation remains pending: {e}"),
                    "todo.review",
                )
            })?;
            if matches!(kind.as_str(), "review" | "remote_review") {
                j.transaction(|| honor_accounting::apply(j, &payload, &receipt))?;
            }
            j.db.execute(
                "UPDATE todo_honor_outbox SET delivered=1 WHERE uid=?1",
                [uid],
            )
            .map_err(failure)?;
        }
    }
}

pub(super) fn ingest(
    j: &Journal,
    id: i64,
    action: &str,
    note: Option<&str>,
    origin_store: &str,
    origin_seq: i64,
) -> Result<()> {
    if !matches!(
        action,
        "review" | "review-completed" | "reopen" | "review-assign"
    ) {
        return Ok(());
    }
    let payload: Value = serde_json::from_str(note.unwrap_or(""))
        .map_err(|_| invalid("Invalid review journal payload."))?;
    if matches!(action, "review" | "review-completed") {
        let key = if action == "review" {
            "review_uid"
        } else {
            "completion_uid"
        };
        if payload[key] != json!(format!("{origin_store}:{origin_seq}"))
            || payload["origin_ticket_id"] != json!(origin(j, id)?)
        {
            return Err(invalid(
                "Review provenance does not match its journal envelope.",
            ));
        }
        if action == "review"
            && (payload["origin_store_id"] != origin_store || payload["origin_seq"] != origin_seq)
        {
            return Err(invalid("Review order does not match its journal envelope."));
        }
    }
    match action {
        "review-assign" => {
            let reviewer = payload["reviewer_id"]
                .as_str()
                .ok_or_else(|| invalid("Missing assigned reviewer."))?;
            j.db.execute("INSERT INTO todo_review_assignments VALUES(?1,?2,1) ON CONFLICT(issue,reviewer_id) DO UPDATE SET active=1",params![id,reviewer]).map_err(failure)?;
            Ok(())
        }
        "review" => save_review(j, id, &payload, true),
        "review-completed" => enqueue(
            j,
            "remote_completion",
            payload["completion_uid"]
                .as_str()
                .ok_or_else(|| invalid("Missing completion identity."))?,
            &payload,
        ),
        _ => {
            let epoch = payload["attempt_epoch"]
                .as_u64()
                .filter(|v| *v <= u32::MAX.into())
                .ok_or_else(|| invalid("Invalid attempt epoch."))?;
            j.db.execute("INSERT INTO todo_honor_epochs VALUES(?1,?2) ON CONFLICT(issue) DO UPDATE SET epoch=MAX(epoch,excluded.epoch)",params![id,epoch]).map_err(failure)?;
            j.db.execute(
                "UPDATE todo_review_assignments SET active=0 WHERE issue=?1",
                [id],
            )
            .map_err(failure)?;
            Ok(())
        }
    }
}

pub(super) fn pending(j: &Journal) -> Result<bool> {
    j.db.query_row(
        "SELECT EXISTS(SELECT 1 FROM todo_honor_outbox WHERE delivered=0)",
        [],
        |r| r.get(0),
    )
    .map_err(failure)
}
