//! The supervisor enrolls approved issues when it claims them.
//! A local user can also enroll an existing issue by setting a ticket state.
use super::super::string;
use super::*;

pub(super) const STATES: &[&str] = &[
    "Backlog",
    "Todo",
    "In Progress",
    "Agent Review",
    "Supervisor Review",
    "Human Review",
    "Rework",
    "PendingCheckin",
    "Merging",
    "Done",
    "Closed",
    "Cancelled",
    "Canceled",
    "Duplicate",
];

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_tickets(
 issue INTEGER PRIMARY KEY REFERENCES issues(id), description TEXT);
CREATE TABLE IF NOT EXISTS todo_comments(
 id INTEGER PRIMARY KEY REFERENCES issue_events(seq), issue INTEGER NOT NULL REFERENCES issues(id),
 body TEXT NOT NULL, resolved INTEGER NOT NULL DEFAULT 0, workpad INTEGER NOT NULL,
 updated_ms INTEGER NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS live_workpad ON todo_comments(issue)
 WHERE workpad=1 AND resolved=0;
CREATE TABLE IF NOT EXISTS todo_attachments(
 issue INTEGER NOT NULL REFERENCES issues(id), url TEXT NOT NULL, title TEXT,
 PRIMARY KEY(issue,url));
CREATE TABLE IF NOT EXISTS todo_relations(
 lhs INTEGER NOT NULL REFERENCES issues(id), rhs INTEGER NOT NULL REFERENCES issues(id),
 PRIMARY KEY(lhs,rhs));";

/// Match harness-neutral level-2 workpad headings: `## Workpad` or `## <Harness> Workpad`
/// (case-insensitive on `Workpad`), preserving full compatibility with `## Codex Workpad`.
fn workpad(text: &str) -> bool {
    text.lines().any(|line| {
        let Some(rest) = line.trim().strip_prefix("## ") else {
            return false;
        };
        let heading = rest.trim();
        if heading.eq_ignore_ascii_case("workpad") {
            return true;
        }
        let mut parts = heading.split_whitespace();
        let Some(first) = parts.next() else {
            return false;
        };
        let Some(second) = parts.next() else {
            return false;
        };
        parts.next().is_none() && !first.is_empty() && second.eq_ignore_ascii_case("workpad")
    })
}

impl Journal {
    pub(in crate::api::tasks::issues) fn ticket(&self, id: i64) -> Result<bool> {
        self.db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM todo_tickets WHERE issue=?)",
                [id],
                |r| r.get(0),
            )
            .map_err(failure)
    }

    pub(super) fn details(&self, id: i64, item: &mut Value) -> Result<()> {
        item["states"] = json!(STATES);
        honor_recovery::details(self, id, item)?;
        let mut q = self
            .db
            .prepare(
                "SELECT c.id,c.body,c.resolved,c.workpad,c.updated_ms,e.actor
            FROM todo_comments c JOIN issue_events e ON e.seq=c.id WHERE c.issue=? ORDER BY c.id",
            )
            .map_err(failure)?;
        let comments=q.query_map([id],|r|Ok(json!({
            "id":r.get::<_,i64>(0)?,"body":r.get::<_,String>(1)?,
            "resolved":r.get::<_,bool>(2)?,"workpad":r.get::<_,bool>(3)?,
            "updated_ms":r.get::<_,i64>(4)?,
            "actor":serde_json::from_str::<Value>(&r.get::<_,String>(5)?).map_err(|_|rusqlite::Error::InvalidQuery)?
        }))).map_err(failure)?.collect::<rusqlite::Result<Vec<_>>>().map_err(failure)?;
        item["comments"] = json!(comments);
        let mut q = self
            .db
            .prepare("SELECT url,title FROM todo_attachments WHERE issue=? ORDER BY rowid")
            .map_err(failure)?;
        let attachments = q
            .query_map([id], |r| {
                Ok(json!({"url":r.get::<_,String>(0)?,"title":r.get::<_,Option<String>>(1)?}))
            })
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?;
        item["attachments"] = json!(attachments);
        let mut q=self.db.prepare("SELECT rhs FROM todo_relations WHERE lhs=?1 UNION SELECT lhs FROM todo_relations WHERE rhs=?1").map_err(failure)?;
        item["related"] = json!(q
            .query_map([id], |r| r.get::<_, i64>(0))
            .map_err(failure)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?);
        let meta = supervisor_gate::ticket_meta(self, id)?;
        item["supervisor_id"] = json!(meta.supervisor_id);
        item["parent_issue"] = json!(meta.parent_issue);
        Ok(())
    }

    fn relate(&self, id: i64, other: i64) -> Result<()> {
        if id == other {
            return Err(invalid("Select a different related issue."));
        }
        self.summary(other)?;
        self.db
            .execute(
                "INSERT OR IGNORE INTO todo_relations VALUES(?,?)",
                params![id.min(other), id.max(other)],
            )
            .map_err(failure)?;
        Ok(())
    }

    pub(super) fn enroll(&self, id: i64) -> Result<()> {
        self.db.execute(
            "INSERT INTO todo_tickets(issue, description) SELECT issue,note FROM issue_events WHERE issue=? AND action='create'",
            [id],
        ).map_err(failure)?;
        Ok(())
    }

    pub(super) fn write_ticket(
        &self,
        create: bool,
        x: &Value,
        actor: &Value,
        human: bool,
    ) -> Result<Value> {
        let action = if create {
            "create"
        } else {
            string(x, "action")?
        };
        let time = now();
        let mut note = x["note"].as_str().unwrap_or_default().to_owned();
        let id = if create {
            let title = string(x, "title")?;
            if title.chars().any(char::is_control) {
                return Err(invalid("Use a one-line title."));
            }
            let priority = x["priority"].as_str().unwrap_or("normal");
            let parent_issue = x["parent"].as_i64();
            let related_issue = x["related"].as_i64();
            let sup_id = supervisor_gate::resolve_inherited_supervisor(
                self,
                x["supervisor"].as_str(),
                parent_issue,
                related_issue,
                human,
            )?;
            if x.get("coins").is_some() {
                return Err(Reply::fail(
                    "deprecated_action",
                    "Ticket bounties are retired. Record a formal review after implementation.",
                    "todo.create",
                ));
            }
            self.db.execute("INSERT INTO issues(title,priority,state,revision,updated_ms) VALUES(?,?,'Todo',0,?)",
                params![title,priority,time]).map_err(failure)?;
            let id = self.db.last_insert_rowid();
            self.db
                .execute(
                    "INSERT INTO todo_tickets(issue,description,supervisor_id,coin_bounty,bounty_pool_remaining,parent_issue) VALUES(?,?,?,?,?,?)",
                    params![id, x["note"].as_str(), sup_id, Option::<i64>::None, Option::<i64>::None, parent_issue],
                )
                .map_err(failure)?;
            if x.get("labels").is_some() {
                self.set_labels(id, x)?;
            }
            if let Some(other) = related_issue {
                self.relate(id, other)?;
            }
            if let Some(other) = x["blockedBy"].as_i64() {
                self.dependency(id, "block", other)?;
            }
            id
        } else {
            let id = x["id"].as_i64().unwrap();
            let cur = self.summary(id)?;
            if !self.ticket(id)? && action == "state" {
                let cur_state = cur["state"].as_str().unwrap_or("");
                if !human
                    && matches!(
                        cur_state,
                        "recorded"
                            | "investigated"
                            | "proposed"
                            | "needs-info"
                            | "revision-requested"
                            | "rejected"
                            | "deferred"
                    )
                {
                    return Err(Reply::fail(
                        "review_required",
                        "Only a local user can approve or enroll an unapproved proposal.",
                        "todo",
                    ));
                }
                self.enroll(id)?;
            }
            id
        };
        if !create {
            match action {
                "review" => return honor_review::record(self, x, actor, human),
                "reopen" => return honor_review::reopen(self, id, actor, human),
                "review-assign" => return honor_review::assign_reviewer(self, id, x, actor, human),
                _ => {}
            }
            if x.get("review_score").is_some() {
                honor_review::record(self, x, actor, human)?;
            }
        }
        let mut comment_id = None;
        match action {
            "create" | "state" => {
                let raw_state = if create && x.get("state").is_none() {
                    "Todo"
                } else {
                    string(x, "state")?
                };
                let supervised_worker = !human
                    && supervisor_gate::ticket_supervisor_id(self, id)?.is_some_and(|sup| {
                        !supervisor_gate::caller_matches_supervisor(&sup, actor)
                    });
                let state = state_norm::normalize_todo_state(raw_state).ok_or_else(|| {
                    invalid(&state_norm::invalid_state_message(
                        raw_state,
                        supervised_worker,
                    ))
                })?;
                let prev_state = self
                    .summary(id)?
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                supervisor_gate::enforce_transition(
                    self,
                    id,
                    &prev_state,
                    state,
                    &note,
                    actor,
                    human,
                )?;
                let completion = if state == "Done" {
                    honor_review::require_pass(self, id, x, human)?
                } else {
                    None
                };
                self.db
                    .execute(
                        "UPDATE issues SET state=?,duplicate_of=NULL WHERE id=?",
                        params![state, id],
                    )
                    .map_err(failure)?;
                if state == "Done" {
                    self.db
                        .execute(
                            "UPDATE todo_review_assignments SET active=0 WHERE issue=?1",
                            [id],
                        )
                        .map_err(failure)?;
                }
                if let Some(review) = completion {
                    honor_review::complete(self, id, actor, review)?;
                }
                if !create {
                    telemetry::record_transition(self, id, &prev_state, state, actor, &note);
                }
            }
            "supervisor" => {
                if !human {
                    return Err(Reply::fail(
                        "supervisor_override_forbidden",
                        "Only a human operator can reassign or clear a ticket's supervisor_id.",
                        "todo",
                    ));
                }
                let raw_sup = x["supervisor"].as_str().unwrap_or("").trim();
                let next_sup = if raw_sup.is_empty() || raw_sup.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(raw_sup.to_string())
                };
                self.db
                    .execute(
                        "UPDATE todo_tickets SET supervisor_id=?1 WHERE issue=?2",
                        params![next_sup, id],
                    )
                    .map_err(failure)?;
                if note.is_empty() {
                    note = format!("supervisor={}", next_sup.as_deref().unwrap_or("none"));
                }
            }
            "comment" => {
                string(x, "note")?;
            }
            "edit-comment" | "remove-comment" | "resolve-comment" => {
                let key = x["comment_id"]
                    .as_i64()
                    .ok_or_else(|| invalid("Supply comment_id."))?;
                comment_id = Some(key);
                let changed=match action {
                    "edit-comment"=>{
                        string(x,"note")?;
                        self.db.execute("UPDATE todo_comments SET body=?,workpad=?,updated_ms=? WHERE id=? AND issue=?",
                            params![note,workpad(&note),time,key,id])
                    }
                    "resolve-comment"=>self.db.execute("UPDATE todo_comments SET resolved=1,updated_ms=? WHERE id=? AND issue=?",params![time,key,id]),
                    _=>self.db.execute("DELETE FROM todo_comments WHERE id=? AND issue=?",params![key,id]),
                }.map_err(failure)?;
                if changed != 1 {
                    return Err(invalid("No such comment on this issue."));
                }
            }
            "attach" => {
                let url = string(x, "url")?;
                if !url.starts_with("https://") && !url.starts_with("http://") {
                    return Err(invalid("Supply an HTTP(S) attachment URL."));
                }
                self.db.execute("INSERT INTO todo_attachments VALUES(?,?,?) ON CONFLICT(issue,url) DO UPDATE SET title=excluded.title",
                    params![id,url,x["note"].as_str()]).map_err(failure)?;
                note = format!("{url} {note}");
            }
            "related" => self.relate(
                id,
                x["related"]
                    .as_i64()
                    .ok_or_else(|| invalid("Supply related."))?,
            )?,
            "assign" => {
                supervisor_gate::enforce_assign(
                    self,
                    id,
                    x["note"].as_str().unwrap_or(""),
                    actor,
                    human,
                )?;
                return self.record_issue("issue.update", x, actor, human);
            }
            "labels" | "priority" | "block" | "unblock" => {
                return self.record_issue("issue.update", x, actor, human)
            }
            _ => return Err(invalid("Unknown Todo update.")),
        }
        self.db
            .execute(
                "UPDATE issues SET updated_ms=? WHERE id=?",
                params![time, id],
            )
            .map_err(failure)?;
        let task = self
            .current(actor["id"].as_str().unwrap())?
            .map(|(key, _)| key);
        self.db.execute("INSERT INTO issue_events(issue,time_ms,actor,task,action,state,revision,note,related)
            SELECT id,?2,?3,?4,?5,state,revision,?6,?7 FROM issues WHERE id=?1",
            params![id,time,actor.to_string(),task,action,note,x["related"].as_i64()]).map_err(failure)?;
        let event = self.db.last_insert_rowid();
        if create {
            self.db
                .execute(
                    "INSERT INTO todo_honor_origins VALUES(?1,?2)",
                    params![id, format!("{}:{id}", replicate::local_store_id(self)?)],
                )
                .map_err(failure)?;
        }
        if action == "comment" {
            self.db
                .execute(
                    "INSERT INTO todo_comments(id,issue,body,workpad,updated_ms) VALUES(?,?,?,?,?)",
                    params![event, id, note, workpad(&note), time],
                )
                .map_err(|_| {
                    invalid("Cannot add comment. Reuse the existing unresolved workpad.")
                })?;
            comment_id = Some(event);
        }
        Ok(json!({"issue":self.summary(id)?,"event":event,"comment_id":comment_id}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workpad_and_state_have_independent_lifetimes() {
        let j = open(Path::new("/missing-backmux-test/journal"), false).unwrap();
        let actor = json!({"id":"test"});
        let call =
            |create, args: Value| j.transaction(|| j.write_ticket(create, &args, &actor, false));
        let created = call(true, json!({"title":"ticket","note":"Description"})).unwrap();
        assert_eq!(created["issue"]["state"], "Todo");
        assert_eq!(
            j.normalized(1, &workflow::Tracker::default()).unwrap()["description"],
            "Description"
        );
        call(
            false,
            json!({"id":1,"action":"state","state":"In Progress"}),
        )
        .unwrap();
        let add = json!({"id":1,"action":"comment","note":"## Codex Workpad\nPlan"});
        let key = call(false, add.clone()).unwrap()["comment_id"].clone();
        assert!(call(false, add.clone()).is_err());
        call(false,json!({"id":1,"action":"edit-comment","comment_id":key,"note":"## Codex Workpad\nChecked"})).unwrap();
        let mut details = json!({});
        j.details(1, &mut details).unwrap();
        assert_eq!(details["comments"][0]["id"], key);
        assert_eq!(details["comments"][0]["body"], "## Codex Workpad\nChecked");
        call(
            false,
            json!({"id":1,"action":"state","state":"Human Review"}),
        )
        .unwrap();
        call(false, json!({"id":1,"action":"state","state":"Merging"})).unwrap();
        call(false, json!({"id":1,"action":"state","state":"Rework"})).unwrap();
        call(
            false,
            json!({"id":1,"action":"remove-comment","comment_id":key}),
        )
        .unwrap();
        assert_ne!(call(false, add).unwrap()["comment_id"], key);
    }

    #[test]
    fn harness_neutral_workpad_headers() {
        for heading in [
            "## Workpad",
            "## workpad",
            "## Codex Workpad",
            "## Claude Workpad",
            "## Gemini Workpad",
            "## Antigravity Workpad",
        ] {
            assert!(
                workpad(&format!("{heading}\nnotes")),
                "expected match: {heading}"
            );
        }
        for heading in [
            "### Workpad",
            "## Summary",
            "## My Custom Workpad Extra",
            "Workpad",
        ] {
            assert!(!workpad(heading), "expected no match: {heading}");
        }
    }
}
