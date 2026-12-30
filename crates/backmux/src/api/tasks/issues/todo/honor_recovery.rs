//! Quarantine unauthenticated Todo copies without losing signed canonical evidence.
use super::*;

pub(super) fn quarantine(
    j: &Journal,
    uid: &str,
    kind: &str,
    p: &Value,
    reason: &str,
) -> Result<()> {
    j.db.execute("INSERT OR IGNORE INTO todo_honor_quarantine(uid,kind,payload,reason,recorded_ms) VALUES(?1,?2,?3,?4,?5)",
        params![uid,kind,p.to_string(),reason,now()]).map_err(failure)?;
    j.db.execute(
        "UPDATE todo_honor_outbox SET delivered=-1 WHERE uid=?1",
        [uid],
    )
    .map_err(failure)?;
    Ok(())
}

/// Only derived tables are repaired. The original Todo event and quarantine remain immutable.
pub(super) fn repair(
    j: &Journal,
    uid: &str,
    kind: &str,
    original: &Value,
    receipt: &Value,
) -> Result<Option<Value>> {
    let reason = receipt["rejected_reason"]
        .as_str()
        .unwrap_or("Replicated review differs from authenticated evidence.");
    let canonical = &receipt["authenticated_payload"];
    let key = if kind == "review" {
        "review_uid"
    } else {
        "completion_uid"
    };
    j.transaction(|| {
        quarantine(j, uid, kind, original, reason)?;
        if canonical[key].as_str() != Some(uid) {
            return Ok(None);
        }
        let origin = canonical["origin_ticket_id"]
            .as_str()
            .ok_or_else(|| invalid("Authenticated review has no ticket origin."))?;
        let mut issue: Option<i64> =
            j.db.query_row(
                "SELECT issue FROM todo_honor_origins WHERE origin_ticket_id=?1",
                [origin],
                |r| r.get(0),
            )
            .optional()
            .map_err(failure)?;
        if issue.is_none() {
            if let Some(id) =
                j.db.query_row(
                    "SELECT issue FROM todo_honor_reviews WHERE review_uid=?1",
                    [uid],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .map_err(failure)?
            {
                if honor_store::origin(j, id)? == origin {
                    issue = Some(id);
                }
            }
        }
        let Some(issue) = issue else { return Ok(None) };
        if kind == "review" {
            j.db.execute("DELETE FROM todo_honor_reviews WHERE review_uid=?1", [uid])
                .map_err(failure)?;
            honor_store::save_review(j, issue, canonical, true)?;
        }
        j.db.execute(
            "UPDATE todo_honor_outbox SET payload=?2,delivered=0 WHERE uid=?1",
            params![uid, canonical.to_string()],
        )
        .map_err(failure)?;
        Ok(Some(canonical.clone()))
    })
}

pub(super) fn details(j: &Journal, id: i64, item: &mut Value) -> Result<()> {
    let mut stmt=j.db.prepare(
        "SELECT r.review_uid,r.score,r.submission_rev,r.payload,o.delivered,q.reason FROM todo_honor_reviews r
         JOIN todo_honor_outbox o ON o.uid=r.review_uid LEFT JOIN todo_honor_quarantine q ON q.uid=r.review_uid
         WHERE r.issue=?1 ORDER BY r.ts_ms DESC,r.origin_store_id DESC,r.origin_seq DESC LIMIT 20"
    ).map_err(failure)?;
    let reviews=stmt.query_map([id],|r|Ok(json!({
        "review_uid":r.get::<_,String>(0)?,"score":r.get::<_,i64>(1)?,"submission_rev":r.get::<_,String>(2)?,
        "evidence":serde_json::from_str::<Value>(&r.get::<_,String>(3)?).unwrap_or(Value::Null),
        "ledger_status":match r.get::<_,i64>(4)? {1=>"verified",-1=>"rejected",_=>"pending_signed_evidence"},
        "quarantined_copy_reason":r.get::<_,Option<String>>(5)?
    }))).map_err(failure)?.collect::<rusqlite::Result<Vec<_>>>().map_err(failure)?;
    item["reviews"] = json!(reviews);
    Ok(())
}
