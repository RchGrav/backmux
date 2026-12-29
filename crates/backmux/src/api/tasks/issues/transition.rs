use super::{failure, invalid, string, Journal, Reply};
use rusqlite::params;
use serde_json::Value;

impl Journal {
    pub(super) fn dependency(&self, id: i64, action: &str, other: i64) -> Result<(), Reply> {
        self.summary(other)?;
        if action == "unblock" {
            if self
                .db
                .execute(
                    "DELETE FROM issue_dependencies WHERE issue=?1 AND requires=?2",
                    params![id, other],
                )
                .map_err(failure)?
                == 0
            {
                return Err(invalid("The dependency does not exist."));
            }
            return Ok(());
        }
        let cycle=self.db.query_row("WITH RECURSIVE links(id) AS (
            SELECT ?2 UNION SELECT requires FROM issue_dependencies d JOIN links l ON d.issue=l.id
            UNION SELECT duplicate_of FROM issues i JOIN links l ON i.id=l.id WHERE duplicate_of IS NOT NULL
        ) SELECT EXISTS(SELECT 1 FROM links WHERE id=?1)",params![id,other],|r|r.get::<_,bool>(0)).map_err(failure)?;
        if cycle {
            return Err(invalid("The issues would form a cycle."));
        }
        if action == "duplicate" {
            self.db
                .execute(
                    "UPDATE issues SET state='duplicate', duplicate_of=?2 WHERE id=?1",
                    params![id, other],
                )
                .map_err(failure)?;
        } else if self
            .db
            .execute(
                "INSERT OR IGNORE INTO issue_dependencies(issue,requires) VALUES(?1,?2)",
                params![id, other],
            )
            .map_err(failure)?
            == 0
        {
            return Err(invalid("This dependency already exists."));
        }
        Ok(())
    }

    // Follow duplicate links when testing a prerequisite. A duplicate may
    // have been closed while its canonical issue still needs work.
    pub(super) fn blocked(&self, id: i64) -> Result<bool, Reply> {
        let blocked=self.db.query_row("WITH RECURSIVE deps(id) AS (
            SELECT requires FROM issue_dependencies WHERE issue=?1
            UNION SELECT duplicate_of FROM issues i JOIN deps ON i.id=deps.id WHERE duplicate_of IS NOT NULL
        ) SELECT EXISTS(SELECT 1 FROM issues i JOIN deps ON i.id=deps.id WHERE state NOT IN ('closed','wont-fix','duplicate','Closed','Duplicate','Cancelled','Canceled','Done'))",
            [id],|r|r.get::<_,bool>(0)).map_err(failure)?;
        Ok(blocked)
    }

    fn unblocked(&self, id: i64) -> Result<(), Reply> {
        let blocked = self.blocked(id)?;
        if blocked {
            return Err(invalid("Resolve open dependencies first."));
        }
        Ok(())
    }

    pub(super) fn transition(
        &self,
        id: i64,
        action: &str,
        args: &Value,
        reviewer: bool,
        actor: &str,
    ) -> Result<String, Reply> {
        let item = self.summary(id)?;
        let state = item["state"].as_str().unwrap();
        let revision = item["revision"].as_i64().unwrap();
        if self
            .db
            .table_exists(None, "todo_tickets")
            .map_err(failure)?
            && self.ticket(id)?
            && !matches!(
                action,
                "labels" | "priority" | "assign" | "block" | "unblock"
            )
        {
            return Err(invalid("Use backmux todo to update this ticket."));
        }
        let closed = matches!(state, "closed" | "wont-fix" | "duplicate");
        let decision = matches!(
            action,
            "approve" | "needs-info" | "revise" | "reject" | "defer" | "wont-fix" | "duplicate"
        );
        let supervised = if !reviewer
            && matches!(action, "verify" | "close")
            && self.db.table_exists(None, "todo_runs").map_err(failure)?
        {
            self.db
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM todo_runs WHERE issue=? AND revision=?)",
                    params![id, revision],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(failure)?
        } else {
            false
        };
        if (decision || supervised) && !reviewer {
            return Err(Reply::fail(
                "review_required",
                "Ask the user to record the decision in the local interface or CLI.",
                "issue",
            ));
        }
        if action == "comment" {
            return Ok(string(args, "note")?.into());
        }
        if closed && action != "reopen" {
            return Err(invalid("Reopen this issue before updating it."));
        }
        if matches!(action, "approve" | "needs-info" | "revise" | "reject")
            && args["revision"].as_i64() != Some(revision)
        {
            return Err(Reply::fail(
                "revision_changed",
                "Review the current proposal. Include its revision in the decision.",
                "issue",
            ));
        }
        if action == "labels" {
            return self.set_labels(id, args);
        }
        let mut note = args["note"].as_str().unwrap_or_default().trim().to_owned();
        if !matches!(
            action,
            "approve" | "start" | "priority" | "block" | "unblock" | "duplicate"
        ) && note.is_empty()
        {
            return Err(invalid("Include a note describing the change or evidence."));
        }
        let to = match action {
            "priority" => {
                let p = string(args, "priority")?;
                self.db
                    .execute("UPDATE issues SET priority=?2 WHERE id=?1", params![id, p])
                    .map_err(failure)?;
                return Ok(p.into());
            }
            "assign" => {
                if note.len() > 200 || note.chars().any(char::is_control) {
                    return Err(invalid("Use a short participant name."));
                }
                if self
                    .db
                    .table_exists(None, "todo_assignee_history")
                    .unwrap_or(false)
                {
                    let ts = super::now();
                    if let Some(prev) = item["assignee"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        let _ = self.db.execute(
                            "INSERT INTO todo_assignee_history(issue,assignee,assigned_by,ts_ms)
                             SELECT ?1,?2,?3,?4 WHERE NOT EXISTS(
                               SELECT 1 FROM todo_assignee_history WHERE issue=?1 AND lower(assignee)=lower(?2)
                             )",
                            params![id, prev, actor, ts],
                        );
                    }
                    let _ = self.db.execute(
                        "INSERT INTO todo_assignee_history(issue,assignee,assigned_by,ts_ms)
                         SELECT ?1,?2,?3,?4 WHERE NOT EXISTS(
                           SELECT 1 FROM todo_assignee_history WHERE issue=?1 AND lower(assignee)=lower(?2)
                         )",
                        params![id, note, actor, ts],
                    );
                }
                self.db
                    .execute(
                        "UPDATE issues SET assignee=?2 WHERE id=?1",
                        params![id, note],
                    )
                    .map_err(failure)?;
                return Ok(note);
            }
            "block" | "unblock" | "duplicate" => {
                let other = args["related"]
                    .as_i64()
                    .ok_or_else(|| invalid("Specify the related issue number."))?;
                self.dependency(id, action, other)?;
                return Ok(note);
            }
            "investigate" => "investigated",
            "propose"
                if matches!(
                    state,
                    "investigated"
                        | "revision-requested"
                        | "proposed"
                        | "approved"
                        | "in-progress"
                        | "rejected"
                ) =>
            {
                self.db
                    .execute("UPDATE issues SET revision=revision+1 WHERE id=?1", [id])
                    .map_err(failure)?;
                "proposed"
            }
            "approve" if state == "proposed" => "approved",
            "needs-info" if state == "proposed" => "needs-info",
            "revise" if state == "proposed" => "revision-requested",
            "reject" if state == "proposed" => "rejected",
            "defer" => "deferred",
            "start" if state == "approved" => {
                self.unblocked(id)?;
                self.db
                    .execute(
                        "UPDATE issues SET assignee=coalesce(assignee,?2) WHERE id=?1",
                        params![id, actor],
                    )
                    .map_err(failure)?;
                if note.is_empty() {
                    note = actor.into();
                }
                "in-progress"
            }
            "fail" if matches!(state, "verified" | "in-progress") => "in-progress",
            "verify" if state == "in-progress" => {
                self.unblocked(id)?;
                "verified"
            }
            "close" if state == "verified" => {
                self.unblocked(id)?;
                "closed"
            }
            "wont-fix" => "wont-fix",
            "reopen" if closed => "recorded",
            _ => {
                return Err(Reply::fail(
                    "invalid_transition",
                    &format!(
                        "Cannot {action} an issue in state {state}. Review the issue history."
                    ),
                    "issue",
                ))
            }
        };
        self.db
            .execute(
                "UPDATE issues SET state=?2,duplicate_of=NULL WHERE id=?1",
                params![id, to],
            )
            .map_err(failure)?;
        Ok(note)
    }
}
