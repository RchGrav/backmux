//! Project issues outlive task selections. Journal's exclusive lock covers
//! the state check, revision check, transition and append in one transaction.
mod read;
pub(crate) mod todo;
mod transition;

use super::{store::now, Journal, Reply, Runner};
use crate::vault::mask::mask_json_value;
use rusqlite::params;
use serde_json::{json, Value};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS issues(
  id INTEGER PRIMARY KEY, title TEXT NOT NULL, state TEXT NOT NULL, priority TEXT NOT NULL,
  assignee TEXT, revision INTEGER NOT NULL, duplicate_of INTEGER REFERENCES issues(id),
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS issue_labels(
 issue INTEGER NOT NULL REFERENCES issues(id), label TEXT NOT NULL, PRIMARY KEY(issue,label));
CREATE TABLE IF NOT EXISTS issue_events(
  seq INTEGER PRIMARY KEY, issue INTEGER NOT NULL REFERENCES issues(id), time_ms INTEGER NOT NULL,
  actor TEXT NOT NULL, task TEXT REFERENCES tasks(id), action TEXT NOT NULL, state TEXT NOT NULL,
  revision INTEGER NOT NULL, note TEXT, related INTEGER REFERENCES issues(id)
);
CREATE INDEX IF NOT EXISTS issue_history ON issue_events(issue,seq);
CREATE TABLE IF NOT EXISTS issue_dependencies(
  issue INTEGER NOT NULL REFERENCES issues(id), requires INTEGER NOT NULL REFERENCES issues(id),
  PRIMARY KEY(issue,requires)
);
CREATE INDEX IF NOT EXISTS blockers ON issue_dependencies(requires);
";

fn failure(_: rusqlite::Error) -> Reply {
    Reply::fail(
        "issue_store",
        "Cannot access the project issue records.",
        "issue",
    )
}

fn invalid(message: &str) -> Reply {
    Reply::fail("invalid_issue", message, "issue")
}

fn string<'a>(args: &'a Value, field: &str) -> Result<&'a str, Reply> {
    args[field]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(&format!("Provide {field} for this issue action.")))
}

impl Runner<'_> {
    // User decisions come through the local interface or CLI. The broker
    // supplies the caller identity. A request cannot set its own origin.
    fn issue_reviewer(&self, participant: &Value) -> bool {
        if participant["persona_id"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return false;
        }
        if self.local_processes("").is_some_and(|source| source.agent_origin()) {
            return false;
        }
        if self.config.caller.reviewer_authorized {
            let forced_agent =
                std::env::var("BACKMUX_TEST_HELP_READER").as_deref() == Ok("agent");
            let in_todo_worker = std::env::var("BACKMUX_TODO_ID")
                .ok()
                .is_some_and(|s| !s.trim().is_empty());
            return !forced_agent && !in_todo_worker;
        }
        if !self.config.caller.local_account
            || self
                .local_processes("")
                .is_some_and(|source| source.agent_origin())
        {
            return false;
        }
        match participant["kind"].as_str() {
            Some("account") => true,
            Some("process") => self
                .local_processes("")
                .and_then(|source| {
                    let id = participant["process"].as_str()?;
                    source.read(&self.config.store_dir, id).ok()
                })
                .is_some_and(|record| !record.acp),
            _ => false,
        }
    }

    pub(in crate::api) fn issue(&self, name: &str, x: &Value) -> Result<Reply, Reply> {
        let who = self.participant()?;
        let journal = Journal::open(&self.task_path()?, name == "issue.create")?;
        journal.db.execute_batch(SCHEMA).map_err(failure)?;
        let mut args = x.clone();
        if let Some(mask) = self.masker {
            for field in ["title", "note", "assignee", "query", "labels"] {
                if let Some(value) = args.get_mut(field) {
                    mask_json_value(value, mask);
                }
            }
        }
        let mut result = match name {
            "issue.list" => journal.issue_list(&args, None)?,
            "issue.show" => journal.issue_show(&args)?,
            "issue.update" | "issue.create" => {
                let reviewer = self.issue_reviewer(&who);
                journal.transaction(|| {
                    if self.operation.is_some_and(|op| !op.admit_effect(name)) {
                        return Err(Reply::fail("cancelled", "Issue update cancelled.", name));
                    }
                    journal.record_issue(name, &args, &who, reviewer)
                })?
            }
            _ => return Err(invalid("Unknown issue operation.")),
        };
        if let Some(mask) = self.masker {
            mask_json_value(&mut result, mask);
        }
        Ok(Reply::ok(result))
    }
}

impl Journal {
    fn labels(&self, id: i64) -> Result<Vec<String>, Reply> {
        let mut q = self
            .db
            .prepare("SELECT label FROM issue_labels WHERE issue=? ORDER BY label")
            .map_err(failure)?;
        let rows = q.query_map([id], |r| r.get(0)).map_err(failure)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failure)
    }
    fn set_labels(&self, id: i64, args: &Value) -> Result<String, Reply> {
        let values = args["labels"]
            .as_array()
            .ok_or_else(|| invalid("Supply labels as an array."))?;
        self.db
            .execute("DELETE FROM issue_labels WHERE issue=?", [id])
            .map_err(failure)?;
        for value in values {
            let label = value.as_str().unwrap_or_default().trim().to_lowercase();
            if label.is_empty() || label.chars().any(char::is_control) {
                return Err(invalid("Use nonempty, single line labels."));
            }
            self.db
                .execute(
                    "INSERT OR IGNORE INTO issue_labels VALUES(?,?)",
                    params![id, label],
                )
                .map_err(failure)?;
        }
        Ok(self.labels(id)?.join(", "))
    }
    fn record_issue(
        &self,
        name: &str,
        args: &Value,
        who: &Value,
        reviewer: bool,
    ) -> Result<Value, Reply> {
        let actor = who["id"].as_str().unwrap();
        let task = self.current(actor)?.map(|(id, _)| id);
        let time = now();
        let (id, action, note) = if name == "issue.create" {
            let title = string(args, "title")?;
            if title.chars().any(char::is_control) {
                return Err(invalid("Use a one-line title."));
            }
            let priority = args["priority"].as_str().unwrap_or("normal");
            self.db
                .execute(
                    "INSERT INTO issues(title,priority,state,revision,updated_ms)
                 VALUES(?1,?2,'recorded',0,?3)",
                    params![title, priority, time],
                )
                .map_err(failure)?;
            let created_id = self.db.last_insert_rowid();
            if args.get("labels").is_some() {
                self.set_labels(created_id, args)?;
            }
            let detail = args["note"].as_str().unwrap_or(title);
            (created_id, "create", format!("[{priority}] {detail}"))
        } else {
            let id = args["id"].as_i64().unwrap();
            let action = string(args, "action")?;
            let note = self.transition(id, action, args, reviewer, actor)?;
            (id, action, note)
        };
        self.db
            .execute(
                "UPDATE issues SET updated_ms=?2 WHERE id=?1",
                params![id, time],
            )
            .map_err(failure)?;
        self.db.execute(
            "INSERT INTO issue_events(issue,time_ms,actor,task,action,state,revision,note,related)
             SELECT id,?2,?3,?4,?5,state,revision,?6,?7 FROM issues WHERE id=?1",
            params![id,time,who.to_string(),task,action,note,args["related"].as_i64()]
        ).map_err(failure)?;
        Ok(json!({"issue": self.summary(id)?, "event": self.db.last_insert_rowid()}))
    }
}

#[cfg(test)]
mod tests;
