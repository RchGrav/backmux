//! Canonical signed review attribution, preserving measured P1–P5 attempt evidence.
use super::*;

pub(super) fn apply(j: &Journal, p: &Value, receipt: &Value) -> Result<()> {
    let uid = p["review_uid"]
        .as_str()
        .ok_or_else(|| invalid("Missing review identity."))?;
    for superseded in receipt["superseded_review_uids"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(old) = superseded.as_str() {
            remove_credit(j, old)?;
        }
    }
    if receipt["canonical"] != true {
        return Ok(());
    }
    let issue: i64 =
        j.db.query_row(
            "SELECT issue FROM todo_honor_reviews WHERE review_uid=?1",
            [uid],
            |r| r.get(0),
        )
        .map_err(failure)?;
    // Remote SQLite row IDs have no meaning here. Keep absent attempts explicitly unknown.
    let local = p["origin_store_id"].as_str() == Some(replicate::local_store_id(j)?.as_str());
    let attempt = p["attempt_id"].as_i64().filter(|_| local);
    let attempt = match attempt {
        Some(id) => {
            j.db.query_row(
                "SELECT attempt_id FROM todo_attempts WHERE attempt_id=?1 AND issue=?2",
                params![id, issue],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(failure)?
        }
        None => None,
    };
    let coins = receipt["canonical_coins"]
        .as_i64()
        .ok_or_else(|| invalid("Missing canonical review accounting."))?;
    j.db.execute(
        "INSERT INTO todo_attempt_coins(tx_key,issue,attempt_id,persona_id,role,coins,award_kind,reason,supervisor_id,event_seq,recorded_ms)
         VALUES(?1,?2,?3,?4,'implementer',?5,'formal_review',?6,?7,?8,?9)
         ON CONFLICT(tx_key) DO UPDATE SET coins=excluded.coins,persona_id=excluded.persona_id",
        params![uid,issue,attempt,p["target_root_id"].as_str(),coins,p["note"].as_str(),p["supervisor_id"].as_str(),p["origin_seq"].as_i64(),p["ts_ms"].as_i64()]
    ).map_err(failure)?;
    let exists: bool =
        j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM todo_honor_telemetry WHERE review_uid=?1)",
            [uid],
            |r| r.get(0),
        )
        .map_err(failure)?;
    if !exists {
        let binding: Option<(Option<i64>, Option<String>)> =
            j.db.query_row(
                "SELECT run,harness FROM todo_attempts WHERE attempt_id=?1",
                [attempt],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(failure)?;
        let pass = p["score"].as_u64().unwrap_or(0) >= 3;
        let rework:bool=j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM todo_honor_reviews h JOIN todo_attempt_coins c ON c.tx_key=h.review_uid
             WHERE h.issue=?1 AND h.attempt_epoch=?2 AND h.target_root_id=?3 AND h.score<3)",
            params![issue,p["attempt_epoch"].as_u64(),p["target_root_id"].as_str()],|r|r.get(0)).map_err(failure)?;
        let outcome = if pass && rework {
            "approved_after_rework"
        } else if pass {
            "approved_first_pass"
        } else {
            "rework"
        };
        j.db.execute("INSERT INTO todo_telemetry(issue,run,harness,reviewer,outcome,rework_count,recorded_ms) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![issue,binding.as_ref().and_then(|b|b.0),binding.as_ref().and_then(|b|b.1.as_deref()).unwrap_or("unknown"),p["reviewer_id"].as_str(),outcome,i64::from(!pass),p["ts_ms"].as_i64()]).map_err(failure)?;
        let telemetry = j.db.last_insert_rowid();
        j.db.execute(
            "INSERT INTO todo_honor_telemetry VALUES(?1,?2)",
            params![uid, telemetry],
        )
        .map_err(failure)?;
    }
    Ok(())
}

/// Retire only derived credit and its telemetry; immutable review evidence remains.
pub(super) fn remove_credit(j: &Journal, uid: &str) -> Result<()> {
    j.db.execute(
        "DELETE FROM todo_attempt_coins WHERE tx_key=?1 AND award_kind='formal_review'",
        [uid],
    )
    .map_err(failure)?;
    j.db.execute(
        "DELETE FROM todo_telemetry WHERE id IN (SELECT telemetry_id FROM todo_honor_telemetry WHERE review_uid=?1)",
        [uid],
    )
    .map_err(failure)?;
    j.db.execute(
        "DELETE FROM todo_honor_telemetry WHERE review_uid=?1",
        [uid],
    )
    .map_err(failure)?;
    Ok(())
}
