//! Append lifecycle records as each reference becomes known. Keep the full
//! transcript in the broker, and only concise failure context in task.activity.
use super::*;

impl Journal {
    pub(super) fn execution_started(
        &self,
        run: i64,
        actor: &Value,
        execution: &Value,
    ) -> Result<()> {
        self.transaction(|| {
            self.db
                .execute(
                    "UPDATE todo_runs SET execution=? WHERE run=?",
                    params![execution.to_string(), run],
                )
                .map_err(failure)?;
            self.run_event(run, actor, "todo.execution", json!({"status":"started"}));
            Ok(())
        })
    }
    pub(super) fn session_started(
        &self,
        run: i64,
        actor: &Value,
        session: Option<&str>,
    ) -> Result<()> {
        self.transaction(|| {
            self.db
                .execute(
                    "UPDATE todo_runs SET session=? WHERE run=?",
                    params![session, run],
                )
                .map_err(failure)?;
            self.run_event(run, actor, "todo.session", json!({"status":"started"}));
            Ok(())
        })
    }
    pub(super) fn run_prompt(&self, run: i64, prompt: &str) -> Result<()> {
        self.db
            .execute(
                "UPDATE todo_runs SET prompt=? WHERE run=?",
                params![prompt, run],
            )
            .map_err(failure)?;
        Ok(())
    }

    pub(super) fn run_event(&self, run: i64, actor: &Value, action: &str, mut detail: Value) {
        if self
            .write_run_event(run, actor, action, &mut detail)
            .is_err()
        {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(),"issue_id={} issue_identifier={} session_id={} run={run} outcome=activity_failed action={action}",detail["issue_id"],detail["issue_identifier"],detail["session_id"]);
        }
    }
    fn write_run_event(
        &self,
        run: i64,
        actor: &Value,
        action: &str,
        detail: &mut Value,
    ) -> Result<()> {
        detail["worker_host"] = self.worker_host(run)?;
        let task = self
            .db
            .query_row(
                "SELECT task,issue,role,attempt,execution,session FROM todo_runs WHERE run=?",
                [run],
                |r| {
                    let id = r.get::<_, i64>(1)?;
                    detail["run"] = json!(run);
                    detail["issue"] = json!(id);
                    detail["issue_id"] = json!(id);
                    detail["issue_identifier"] = json!(format!("BM-{id}"));
                    detail["role"] = json!(r.get::<_, String>(2)?);
                    detail["attempt"] = json!(r.get::<_, i64>(3)?);
                    detail["execution"] = r
                        .get::<_, Option<String>>(4)?
                        .and_then(|s| serde_json::from_str(&s).ok())
                        .unwrap_or_default();
                    detail["session_id"] = json!(r.get::<_, Option<String>>(5)?);
                    r.get::<_, String>(0)
                },
            )
            .map_err(failure)?;
        self.event(&task, actor["id"].as_str().unwrap(), action, detail)?;
        Ok(())
    }

    // Older releases stored the session and reason only in todo_runs. Join
    // those on read without rewriting any recorded event or its timestamp.
    pub(in crate::api::tasks) fn correlate(&self, task: &str, events: &mut [Value]) -> Result<()> {
        for event in events {
            let action = event["action"].as_str().unwrap_or_default();
            if !matches!(action, "todo.run" | "todo.result") {
                continue;
            }
            let result = action == "todo.result";
            let detail = &mut event["detail"];
            let Some(id) = detail["issue"].as_i64() else {
                continue;
            };
            detail["issue_id"] = json!(id);
            detail["issue_identifier"] = json!(format!("BM-{id}"));
            if !detail["execution"].is_null() && !detail["session_id"].is_null() {
                continue;
            }
            self.db.query_row("SELECT execution,session,substr(output,1,512) FROM todo_runs WHERE task=? AND issue=? AND run=?",
                params![task,id,detail["run"].as_i64()],|r|{
                    detail["execution"]=r.get::<_,Option<String>>(0)?.and_then(|s|serde_json::from_str(&s).ok()).unwrap_or_default();
                    detail["session_id"]=json!(r.get::<_,Option<String>>(1)?);
                    if result && matches!(detail["status"].as_str(),Some("failed"|"retry"|"interrupted"|"stopped")) {
                        detail["reason"]=json!(r.get::<_,Option<String>>(2)?);
                    }
                    Ok(())
                }).optional().map_err(failure)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logging_failure_does_not_lose_a_retry() {
        let j = open(Path::new("/missing-backmux-test/journal"), false).unwrap();
        let actor = json!({"id":"tester"});
        j.write_ticket(true, &json!({"title":"Copper"}), &actor, true)
            .unwrap();
        let task = j.create("Copper").unwrap();
        j.db.execute(
            "INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,task)
          VALUES(1,0,'owner','implementation','fake',1,'running',1,?)",
            [task["id"].as_str()],
        )
        .unwrap();
        j.db.execute_batch(
            "CREATE TRIGGER fail_activity BEFORE INSERT ON events
            BEGIN SELECT RAISE(ABORT, 'log sink unavailable'); END;",
        )
        .unwrap();
        j.transaction(|| j.complete(1, "retry", "failed", Some(42), &actor))
            .unwrap();
        assert_eq!(j.last(1, 0).unwrap()["due_ms"], 42);
    }
    #[test]
    fn retained_task_records_recover_session_and_failure_context() {
        let j = open(Path::new("/missing-backmux-test/journal"), false).unwrap();
        let actor = json!({"id":"tester"});
        j.write_ticket(true, &json!({"title":"Copper"}), &actor, true)
            .unwrap();
        let task = j.create("Copper").unwrap();
        let key = task["id"].as_str().unwrap();
        j.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,execution,session,output,task)
          VALUES(1,0,'owner','implementation','fake',1,'failed',1,?,'acp-123','TODO_BLOCKED Copper requires review.',?)",
          params![json!({"process":"p1"}).to_string(),key]).unwrap();
        j.event(key, "tester", "todo.run", &json!({"issue":1,"run":1}))
            .unwrap();
        j.event(
            key,
            "tester",
            "todo.result",
            &json!({"issue":1,"run":1,"status":"failed"}),
        )
        .unwrap();
        let events = j.page(Some(key), &json!({})).unwrap();
        for row in events["events"].as_array().unwrap() {
            let detail = &row["detail"];
            assert_eq!(detail["issue_identifier"], "BM-1");
            assert_eq!(detail["issue_id"], 1);
            assert_eq!(detail["execution"]["process"], "p1");
            assert_eq!(detail["session_id"], "acp-123");
            if row["action"] == "todo.result" {
                assert_eq!(detail["reason"], "TODO_BLOCKED Copper requires review.");
            }
        }
    }
}
