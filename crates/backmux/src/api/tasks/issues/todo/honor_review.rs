//! Formal Todo review marks: scoped authority, journal-first delivery, and acceptance fence.
use super::*;

fn reviewer_active(j: &Journal, id: i64, actor: &Value) -> Result<bool> {
    for token in supervisor_identity::actor_canonical_tokens(actor) {
        let active: bool = j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM todo_review_assignments WHERE issue=?1 AND reviewer_id=?2 AND active=1)
             OR EXISTS(SELECT 1 FROM todo_attempts WHERE issue=?1 AND role='reviewer' AND finished_ms IS NULL
             AND (persona_id=?2 OR persona_name=?2))", params![id,token], |r| r.get(0)
        ).map_err(failure)?;
        if active {
            return Ok(true);
        }
    }
    Ok(false)
}

fn historical(j: &Journal, id: i64) -> Result<Vec<String>> {
    let mut q = j.db.prepare(
        "SELECT assignee FROM todo_assignee_history WHERE issue=?1
         UNION SELECT persona_id FROM todo_attempts WHERE issue=?1 AND role='implementer' AND persona_id IS NOT NULL
         UNION SELECT persona_name FROM todo_attempts WHERE issue=?1 AND role='implementer' AND persona_name IS NOT NULL
         UNION SELECT agent FROM todo_runs WHERE issue=?1 AND role='implementation'"
    ).map_err(failure)?;
    let rows = q
        .query_map([id], |r| r.get(0))
        .map_err(failure)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(failure);
    rows
}

pub(super) fn record(j: &Journal, x: &Value, actor: &Value, human: bool) -> Result<Value> {
    let id = x["id"]
        .as_i64()
        .ok_or_else(|| invalid("Supply a ticket ID."))?;
    let issue = j.summary(id)?;
    let score = x["review_score"]
        .as_u64()
        .filter(|v| *v <= 5)
        .ok_or_else(|| invalid("Provide review_score from 0 through 5."))?;
    let note = x["note"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("Provide a concrete review note."))?;
    if matches!(score, 0 | 5) && note.chars().filter(|c| !c.is_whitespace()).count() < 20 {
        return Err(invalid("Scores 0 and 5 require at least 20 non-whitespace characters of concrete justification."));
    }
    let revision = x["submission_rev"].as_str().filter(|s|!s.trim().is_empty())
        .ok_or_else(|| invalid("Supply --submission-rev with the reviewed commit or bundle digest, or bind a local workspace."))?;
    let attempt: Option<(i64,Option<i64>,Option<String>)> = j.db.query_row(
        "SELECT attempt_id,run,COALESCE(persona_id,persona_name) FROM todo_attempts WHERE issue=?1 AND role='implementer' ORDER BY attempt_id DESC LIMIT 1",
        [id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))
    ).optional().map_err(failure)?;
    let target = issue["assignee"].as_str().filter(|s|!s.trim().is_empty())
        .or_else(||attempt.as_ref().and_then(|v|v.2.as_deref())).filter(|s|!s.is_empty())
        .ok_or_else(|| invalid("Assign a resolved builder persona or bind an implementation attempt before reviewing."))?;
    let store = honor_store::store_dir(j)
        .ok_or_else(|| invalid("Review scoring requires a persistent project journal."))?;
    let supervisor = supervisor_gate::ticket_supervisor_id(j, id)?;
    let mut payload = crate::personas::honor::validate_todo_review(
        store,
        actor,
        target,
        &historical(j, id)?,
        supervisor.as_deref(),
        reviewer_active(j, id, actor)?,
        human,
    )
    .map_err(|e| Reply::fail("review_forbidden", &e, "todo.review"))?;
    if let Some(invalidates) = x["invalidates_review_uid"].as_str() {
        if score >= 3 {
            return Err(invalid(
                "A regression finding requires a failed review score.",
            ));
        }
        if !human
            && !supervisor
                .as_deref()
                .is_some_and(|s| supervisor_identity::caller_matches_supervisor(s, actor))
        {
            return Err(Reply::fail(
                "review_forbidden",
                "Only the bound supervisor or human operator may confirm an escaped defect.",
                "todo.review",
            ));
        }
        let prior:Option<String>=j.db.query_row(
            "SELECT payload FROM todo_honor_reviews WHERE review_uid=?1 AND issue=?2 AND attempt_epoch=?3 AND submission_rev=?4 AND score>=3",
            params![invalidates,id,honor_store::epoch(j,id)?,revision],|r|r.get(0)).optional().map_err(failure)?;
        if prior.is_none() {
            return Err(invalid(
                "Reference a passing review of this exact ticket attempt and submission revision.",
            ));
        }
        payload["invalidates_review_uid"] = json!(invalidates);
        payload["invalidation_authority"] = json!(if human { "operator" } else { "supervisor" });
    }
    let sid = replicate::local_store_id(j)?;
    let origin = honor_store::origin(j, id)?;
    j.db.execute(
        "INSERT OR IGNORE INTO todo_honor_origins VALUES(?1,?2)",
        params![id, origin],
    )
    .map_err(failure)?;
    let epoch = honor_store::epoch(j, id)?;
    let ts = now();
    payload["origin_ticket_id"] = json!(origin);
    payload["attempt_epoch"] = json!(epoch);
    payload["submission_rev"] = json!(revision);
    payload["score"] = json!(score);
    payload["note"] = json!(note);
    payload["ts_ms"] = json!(ts);
    payload["origin_store_id"] = json!(sid);
    let attempt = attempt.filter(|a| {
        a.2.as_deref().is_some_and(|selector| {
            crate::personas::honor::resolve_root(store, selector)
                .ok()
                .as_deref()
                == payload["target_root_id"].as_str()
        })
    });
    payload["attempt_id"] = json!(attempt.as_ref().map(|a| a.0));
    payload["run_id"] = json!(attempt.as_ref().and_then(|a| a.1));
    payload["project_id"] =
        j.db.query_row(
            "SELECT project_id FROM todo_sync_meta WHERE singleton=1",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .map_err(failure)?
        .map_or_else(|| json!(sid), Value::from);
    payload["issue_id"] = json!(id);
    payload["accepted_done"] = json!(false);
    let event = honor_store::event(j, id, "review", actor, &payload)?;
    payload["review_uid"] = json!(format!("{sid}:{event}"));
    payload["origin_seq"] = json!(event);
    if payload["reviewer_id"].as_str().is_some() {
        let completion = honor_store::event(
            j,
            id,
            "reviewer-completed",
            actor,
            &json!({"review_uid":payload["review_uid"]}),
        )?;
        payload["reviewer_completion_uid"] = json!(format!("{sid}:{completion}"));
    }
    j.db.execute(
        "UPDATE issue_events SET note=?1 WHERE seq=?2",
        params![payload.to_string(), event],
    )
    .map_err(failure)?;
    honor_store::save_review(j, id, &payload, false)?;
    Ok(json!({"issue":issue,"event":event,"review":payload,"ledger_pending":true}))
}

/// A state change cannot silently drop builder credit. Administrative bypass is explicit.
pub(super) fn require_pass(j: &Journal, id: i64, x: &Value, human: bool) -> Result<Option<Value>> {
    if x["unscored"] == true {
        if !human {
            return Err(Reply::fail(
                "operator_required",
                "Only a human operator may use --unscored.",
                "todo.update",
            ));
        }
        return Ok(None);
    }
    let issue = j.summary(id)?;
    let assigned = issue["assignee"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty());
    let attempt: bool =
        j.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM todo_attempts WHERE issue=?1 AND role='implementer')",
            [id],
            |r| r.get(0),
        )
        .map_err(failure)?;
    if !assigned && !attempt {
        return Ok(None);
    }
    let store = honor_store::store_dir(j)
        .ok_or_else(|| invalid("A scored acceptance requires a persistent project journal."))?;
    let target: Option<String> = j.db.query_row(
        "SELECT COALESCE(persona_id,persona_name) FROM todo_attempts WHERE issue=?1 AND role='implementer' ORDER BY attempt_id DESC LIMIT 1",
        [id],|r|r.get(0)).optional().map_err(failure)?.flatten();
    let target = issue["assignee"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or(target.as_deref())
        .ok_or_else(|| invalid("Assign the builder before accepting Done."))?;
    let personas = crate::personas::store::PersonaStore::open_readonly(store)
        .map_err(|e| invalid(&e))?
        .ok_or_else(|| invalid("Persona ledger unavailable."))?;
    let root = personas
        .resolve_root_account(target)
        .map_err(|e| invalid(&e))?
        .persona_id;
    let mut stmt = j.db.prepare(
        "SELECT h.payload FROM todo_honor_reviews h JOIN todo_honor_outbox o ON o.uid=h.review_uid WHERE issue=?1 AND attempt_epoch=?2 AND score>=3 AND (o.kind='review' OR o.delivered=1) ORDER BY ts_ms,origin_store_id,origin_seq"
    ).map_err(failure)?;
    let rows = stmt
        .query_map(params![id, honor_store::epoch(j, id)?], |r| {
            r.get::<_, String>(0)
        })
        .map_err(failure)?;
    for row in rows {
        let payload: Value = serde_json::from_str(&row.map_err(failure)?)
            .map_err(|_| invalid("Invalid stored review."))?;
        let reviewed = payload["target_root_id"].as_str().unwrap_or("");
        if personas.review_root(reviewed).map_err(|e| invalid(&e))? == root {
            return Ok(Some(payload));
        }
    }
    Err(Reply::fail("passing_review_required","Record a passing review with `backmux todo review <id> --score <0..5> --note <summary>` before Done. Human operators may explicitly use --unscored for administrative work.","todo.update"))
}

pub(super) fn complete(j: &Journal, id: i64, actor: &Value, mut payload: Value) -> Result<()> {
    let ts = now();
    payload["accepted_done"] = json!(true);
    payload["completed_ms"] = json!(ts);
    let seq = honor_store::event(j, id, "review-completed", actor, &payload)?;
    let uid = format!("{}:{seq}", replicate::local_store_id(j)?);
    payload["completion_uid"] = json!(uid);
    j.db.execute(
        "UPDATE issue_events SET note=?1 WHERE seq=?2",
        params![payload.to_string(), seq],
    )
    .map_err(failure)?;
    honor_store::enqueue(j, "completion", &uid, &payload)
}

pub(super) fn reopen(j: &Journal, id: i64, actor: &Value, human: bool) -> Result<Value> {
    if !human {
        return Err(Reply::fail(
            "operator_required",
            "Only a human operator can reopen a reviewed ticket attempt.",
            "todo.update",
        ));
    }
    if j.summary(id)?["state"] != "Done" {
        return Err(invalid(
            "Only accepted Done tickets can start a new attempt epoch.",
        ));
    }
    let epoch = honor_store::epoch(j, id)?
        .checked_add(1)
        .ok_or_else(|| invalid("Attempt epoch exhausted."))?;
    j.db.execute("INSERT INTO todo_honor_epochs VALUES(?1,?2) ON CONFLICT(issue) DO UPDATE SET epoch=excluded.epoch",params![id,epoch]).map_err(failure)?;
    j.db.execute(
        "UPDATE todo_review_assignments SET active=0 WHERE issue=?1",
        [id],
    )
    .map_err(failure)?;
    j.db.execute(
        "UPDATE issues SET state='Todo',updated_ms=?2 WHERE id=?1",
        params![id, now()],
    )
    .map_err(failure)?;
    let event = honor_store::event(j, id, "reopen", actor, &json!({"attempt_epoch":epoch}))?;
    Ok(json!({"issue":j.summary(id)?,"event":event}))
}

pub(super) fn assign_reviewer(
    j: &Journal,
    id: i64,
    x: &Value,
    actor: &Value,
    human: bool,
) -> Result<Value> {
    if !human {
        return Err(Reply::fail(
            "operator_required",
            "Only a human operator can bind an independent reviewer.",
            "todo.update",
        ));
    }
    let reviewer = x["reviewer"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid("Provide a reviewer persona ID."))?;
    let store = honor_store::store_dir(j)
        .ok_or_else(|| invalid("Reviewer assignments require a persistent project journal."))?;
    let reviewer =
        crate::personas::honor::resolve_root(store, reviewer).map_err(|e| invalid(&e))?;
    j.db.execute("INSERT INTO todo_review_assignments VALUES(?1,?2,1) ON CONFLICT(issue,reviewer_id) DO UPDATE SET active=1",params![id,reviewer]).map_err(failure)?;
    let event = honor_store::event(
        j,
        id,
        "review-assign",
        actor,
        &json!({"reviewer_id":reviewer}),
    )?;
    Ok(json!({"issue":j.summary(id)?,"event":event}))
}
