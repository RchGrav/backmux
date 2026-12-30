//! Automatic lifecycle hooks linking resolved model telemetry, review transitions
//! (distinct implementer vs reviewer outcomes), and idempotent coin events to
//! `todo_attempts` (`P1` / `#203`).
use super::attribution::{
    append_model_interval_if_changed, clean_opt, upsert_attempt, AttemptRecordInput,
};
use super::*;

/// Automatically update resolved model/provider/version/effort on an active attempt
/// when actual run or provider telemetry arrives.
#[allow(clippy::too_many_arguments)]
pub(super) fn observe_resolved_model(
    j: &Journal,
    run_id: Option<i64>,
    issue_id: Option<i64>,
    persona_id: Option<&str>,
    harness: Option<&str>,
    provider: Option<&str>,
    resolved_model: Option<&str>,
    model_version: Option<&str>,
    reasoning_effort: Option<&str>,
    ts_ms: i64,
) {
    let aid_opt: Option<i64> = if let Some(r) = run_id {
        j.db.query_row(
            "SELECT attempt_id FROM todo_attempts WHERE run=?1",
            [r],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    } else if let Some(iid) = issue_id {
        j.db.query_row(
            "SELECT attempt_id FROM todo_attempts WHERE issue=?1 ORDER BY attempt_id DESC LIMIT 1",
            [iid],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    } else {
        None
    };

    if let Some(aid) = aid_opt {
        let _ = j.db.execute(
            "UPDATE todo_attempts SET
               persona_id=COALESCE(?1, persona_id),
               harness=COALESCE(?2, harness),
               provider=COALESCE(?3, provider),
               resolved_model=COALESCE(?4, resolved_model),
               model_version=COALESCE(?5, model_version),
               reasoning_effort=COALESCE(?6, reasoning_effort)
             WHERE attempt_id=?7",
            params![
                clean_opt(persona_id),
                clean_opt(harness),
                clean_opt(provider),
                clean_opt(resolved_model),
                clean_opt(model_version),
                clean_opt(reasoning_effort),
                aid,
            ],
        );
        let _ = append_model_interval_if_changed(
            j,
            aid,
            provider,
            resolved_model,
            model_version,
            reasoning_effort,
            ts_ms,
        );
    } else if let Some(iid) = issue_id {
        let started_ms = run_id
            .and_then(|run| {
                j.db.query_row("SELECT started_ms FROM todo_runs WHERE run=?", [run], |r| {
                    r.get::<_, i64>(0)
                })
                .ok()
            })
            .unwrap_or(ts_ms);
        let _ = upsert_attempt(
            j,
            None,
            &AttemptRecordInput {
                issue: iid,
                run: run_id,
                persona_selector: persona_id.map(str::to_string),
                harness: harness.map(str::to_string),
                provider: provider.map(str::to_string),
                resolved_model: resolved_model.map(str::to_string),
                model_version: model_version.map(str::to_string),
                reasoning_effort: reasoning_effort.map(str::to_string),
                started_ms: Some(started_ms),
                ..Default::default()
            },
        );
    }
}

/// Update implementer attempt outcome and record distinct reviewer contribution
/// when a review transition occurs.
#[allow(clippy::too_many_arguments)]
pub(super) fn record_review_transition_attribution(
    j: &Journal,
    store_dir: Option<&Path>,
    issue_id: i64,
    impl_run_id: Option<i64>,
    impl_harness: Option<&str>,
    outcome: &str,
    rework_inc: i64,
    findings: i64,
    reviewer_actor: &Value,
    ts_ms: i64,
) {
    let impl_aid: Option<i64> = if let Some(r) = impl_run_id {
        j.db.query_row(
            "SELECT attempt_id FROM todo_attempts WHERE run=?1",
            [r],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    } else {
        None
    }
    .or_else(|| {
        j.db.query_row(
            "SELECT attempt_id FROM todo_attempts
             WHERE issue=?1 AND role='implementer'
             ORDER BY attempt_id DESC LIMIT 1",
            [issue_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    });

    if let Some(aid) = impl_aid {
        let _ = j.db.execute(
            "UPDATE todo_attempts SET
               outcome=?1,
               rework_count=rework_count + ?2,
               review_findings=review_findings + ?3,
               finished_ms=COALESCE(finished_ms, ?4)
             WHERE attempt_id=?5",
            params![outcome, rework_inc, findings, ts_ms, aid],
        );
        let _ = j.db.execute(
            "UPDATE todo_attempt_models SET ended_ms=?1 WHERE attempt_id=?2 AND ended_ms IS NULL",
            params![ts_ms, aid],
        );
    } else {
        let _ = upsert_attempt(
            j,
            store_dir,
            &AttemptRecordInput {
                issue: issue_id,
                run: impl_run_id,
                role: Some("implementer".into()),
                harness: impl_harness.filter(|&h| h != "unknown").map(str::to_string),
                started_ms: Some(ts_ms),
                finished_ms: Some(ts_ms),
                review_findings: Some(findings),
                rework_count: Some(rework_inc),
                outcome: Some(outcome.into()),
                ..Default::default()
            },
        );
    }

    let rev_sel = reviewer_actor["persona_id"]
        .as_str()
        .or_else(|| reviewer_actor["name"].as_str())
        .or_else(|| reviewer_actor["harness"].as_str());
    let rev_harness = reviewer_actor["harness"].as_str();
    if rev_sel.is_some() || rev_harness.is_some() {
        let open_rev: Option<i64> =
            j.db.query_row(
                "SELECT attempt_id FROM todo_attempts
                 WHERE issue=?1 AND role='reviewer' AND outcome='in_progress'
                 ORDER BY attempt_id DESC LIMIT 1",
                [issue_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let rev_outcome = if outcome == "rework" {
            "changes_requested"
        } else {
            "review_approved"
        };
        if let Some(raid) = open_rev {
            let _ = j.db.execute(
                "UPDATE todo_attempts SET
                   outcome=?1,
                   review_findings=review_findings + ?2,
                   finished_ms=COALESCE(finished_ms, ?3)
                 WHERE attempt_id=?4",
                params![rev_outcome, findings, ts_ms, raid],
            );
            let _ = j.db.execute(
                "UPDATE todo_attempt_models SET ended_ms=?1 WHERE attempt_id=?2 AND ended_ms IS NULL",
                params![ts_ms, raid],
            );
        } else {
            let _ = upsert_attempt(
                j,
                store_dir,
                &AttemptRecordInput {
                    issue: issue_id,
                    persona_selector: rev_sel.map(str::to_string),
                    role: Some("reviewer".into()),
                    harness: rev_harness.map(str::to_string),
                    started_ms: Some(ts_ms),
                    finished_ms: Some(ts_ms),
                    review_findings: Some(findings),
                    outcome: Some(rev_outcome.into()),
                    ..Default::default()
                },
            );
        }
    }
}

/// Idempotently link a coin award and its reason onto `todo_attempt_coins`.
/// Replaying the same `tx_key` is a strict no-op (`INSERT OR IGNORE`) and returns `false`.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn link_coin_award_idempotent(
    j: &Journal,
    tx_key: &str,
    issue_id: i64,
    persona_id: &str,
    persona_name: Option<&str>,
    coins: u64,
    award_kind: &str,
    reason: &str,
    supervisor_id: Option<&str>,
    event_seq: Option<i64>,
) -> Result<bool> {
    if j.summary(issue_id).is_err() {
        return Ok(false);
    }
    let prefer_role = if award_kind == "investigation_or_integrity" {
        "reviewer"
    } else if award_kind == "epic_supervision" {
        "supervisor"
    } else {
        "implementer"
    };
    let matched_attempt: Option<(i64, String)> = j
        .db
        .query_row(
            "SELECT attempt_id, role FROM todo_attempts
             WHERE issue=?1 AND (persona_id=?2 OR (?3 IS NOT NULL AND lower(persona_name)=lower(?3)))
             ORDER BY (role=?4) DESC, attempt_id DESC LIMIT 1",
            params![issue_id, persona_id, persona_name, prefer_role],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(failure)?;

    let (aid, role) = match matched_attempt {
        Some((a, r)) => (Some(a), r),
        None => (None, prefer_role.to_string()),
    };
    let changed = j
        .db
        .execute(
            "INSERT OR IGNORE INTO todo_attempt_coins(
               tx_key,issue,attempt_id,persona_id,persona_name,role,coins,award_kind,reason,supervisor_id,event_seq,recorded_ms
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                tx_key,
                issue_id,
                aid,
                persona_id,
                persona_name,
                role,
                coins as i64,
                award_kind,
                reason,
                supervisor_id,
                event_seq,
                now(),
            ],
        )
        .map_err(failure)?;
    Ok(changed > 0)
}
