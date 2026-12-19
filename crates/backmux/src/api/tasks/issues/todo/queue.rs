//! Claims and their effects on issue history commit together. No task lock
//! spans Git, a broker launch, a network operation or a wait.
use super::*;

pub(super) struct Claim {
    pub run: i64,
    pub id: i64,
    pub revision: i64,
    pub role: String,
    pub attempt: i64,
    pub workspace: PathBuf,
    pub prompt: String,
    pub render_error: Option<Reply>,
    pub plan: Value,
}
pub(super) enum Choice {
    Start(i64, i64),
    Wait(i64),
    Empty,
}

impl Journal {
    pub(super) fn last(&self, id: i64, rev: i64) -> Result<Value> {
        self.db.query_row("SELECT run,status,role,attempt,due_ms,task,agent,started_ms,finished_ms,owner FROM todo_runs
 WHERE issue=? AND revision=? ORDER BY run DESC LIMIT 1",params![id,rev],|r|Ok(json!({
 "owner":r.get::<_,String>(9)?,"run":r.get::<_,i64>(0)?,"status":r.get::<_,String>(1)?,"role":r.get::<_,String>(2)?,
 "attempt":r.get::<_,i64>(3)?,"due_ms":r.get::<_,Option<i64>>(4)?,"task":r.get::<_,Option<String>>(5)?,
 "agent":r.get::<_,String>(6)?,"started_ms":r.get::<_,i64>(7)?,"finished_ms":r.get::<_,Option<i64>>(8)?
 }))).optional().map_err(failure).map(Option::unwrap_or_default)
    }
    pub(super) fn retry(&self, id: i64) -> Result<Value> {
        let issue = self.summary(id)?;
        let last = self.last(id, issue["revision"].as_i64().unwrap())?;
        if !self.ticket(id)? || last.is_null() || last["status"] == "running" || last["due_ms"] == 0
        {
            return Err(invalid("Select a finished Todo attempt."));
        }
        self.db
            .execute(
                "UPDATE todo_runs SET due_ms=0 WHERE run=?",
                [last["run"].as_i64()],
            )
            .map_err(failure)?;
        Ok(json!({"id":id,"queued":true}))
    }
    pub(super) fn choose(
        &self,
        x: &Value,
        flow: &workflow::Flow,
        slots: bool,
        owner: &str,
    ) -> Result<Choice> {
        let mut stmt=self.db.prepare("SELECT id,revision,state FROM issues i JOIN todo_tickets t ON i.id=t.issue
 WHERE (?1 IS NULL OR id=?1) ORDER BY CASE priority WHEN 'critical' THEN 1 WHEN 'high' THEN 2 WHEN 'normal' THEN 3 WHEN 'low' THEN 4 ELSE 5 END,
 (SELECT time_ms FROM issue_events e WHERE e.issue=i.id ORDER BY seq LIMIT 1),'BM-'||id").map_err(failure)?;
        let mut next: Option<i64> = None;
        let mut rows = stmt.query([x["id"].as_i64()]).map_err(failure)?;
        while let Some(row) = rows.next().map_err(failure)? {
            let id: i64 = row.get(0).map_err(failure)?;
            let rev: i64 = row.get(1).map_err(failure)?;
            let state: String = row.get(2).map_err(failure)?;
            let last = self.last(id, rev)?;
            if last["status"] == "running" {
                continue;
            }
            let same = last["owner"] == owner;
            if !flow.tracker.routes(self, id, &state)? {
                if same && last["due_ms"].is_number() {
                    self.db
                        .execute(
                            "UPDATE todo_runs SET due_ms=NULL WHERE run=?",
                            [last["run"].as_i64()],
                        )
                        .map_err(failure)?;
                }
                if same && last["status"] == "blocked" {
                    self.db
                        .execute(
                            "UPDATE todo_runs SET status='released' WHERE run=?",
                            [last["run"].as_i64()],
                        )
                        .map_err(failure)?;
                }
                continue;
            }
            let due = last["due_ms"].as_i64().filter(|_| same);
            if same
                && due.is_none()
                && matches!(
                    last["status"].as_str(),
                    Some("blocked" | "failed" | "limit")
                )
            {
                continue;
            }
            let mut attempt = 0;
            if let Some(ms) = due {
                if ms > now() {
                    next = Some(ms.min(next.unwrap_or(i64::MAX)));
                    continue;
                }
                if ms > 0 {
                    attempt = if last["status"] == "continuation" {
                        1
                    } else {
                        last["attempt"].as_i64().unwrap() + 1
                    };
                    if let Some(n) = self
                        .db
                        .query_row(
                            "SELECT attempt FROM todo_requeues WHERE run=?",
                            [last["run"].as_i64()],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()
                        .map_err(failure)?
                    {
                        attempt = n;
                    }
                }
            }
            let mut room = slots;
            if let Some(cap) = flow
                .limits
                .max_concurrent_agents_by_state
                .get(&state.trim().to_lowercase())
                .and_then(Value::as_i64)
            {
                let count:i64=self.db.query_row("SELECT count(*) FROM todo_runs r JOIN issues i ON i.id=r.issue WHERE r.status='running' AND i.state=? COLLATE NOCASE",[&state],|r|r.get(0)).map_err(failure)?;
                room &= count < cap;
            }
            if !room {
                if due.is_some_and(|ms| ms > 0) {
                    let run = last["run"].as_i64();
                    let later = now() + flow.limits.backoff(attempt + 1);
                    self.db
                        .execute(
                            "UPDATE todo_runs SET due_ms=? WHERE run=?",
                            params![later, run],
                        )
                        .map_err(failure)?;
                    self.db
                        .execute(
                            "INSERT OR REPLACE INTO todo_waits VALUES(?,?)",
                            params![run, "no available orchestrator slots"],
                        )
                        .map_err(failure)?;
                    self.db
                        .execute(
                            "INSERT OR REPLACE INTO todo_requeues VALUES(?,?)",
                            params![run, attempt + 1],
                        )
                        .map_err(failure)?;
                    next = Some(later.min(next.unwrap_or(i64::MAX)));
                }
                continue;
            }
            return Ok(Choice::Start(id, attempt));
        }
        Ok(next.map(Choice::Wait).unwrap_or(Choice::Empty))
    }

    pub(super) fn eligible(&self, id: i64, tracker: &workflow::Tracker) -> Result<bool> {
        let item = self.summary(id)?;
        tracker.routes(self, id, item["state"].as_str().unwrap())
    }
    pub(super) fn claim(
        &self,
        id: i64,
        attempt: i64,
        ctx: &supervisor::Context,
        flow: &workflow::Flow,
        x: &Value,
        runner: &Runner<'_>,
    ) -> Result<Claim> {
        let issue = self.summary(id)?;
        let rev = issue["revision"].as_i64().unwrap();
        let last = self.last(id, rev)?;
        let workspace = workspace::location(ctx.path, ctx.project, id, rev, flow);
        let role = String::from("implementation");

        let mut plan = json!({"cwd":workspace});
        let agent = if let Some(s) = x["harness"].as_str() {
            plan["harness"] = json!(s);
            s
        } else {
            let command = &x["command"];
            plan["command"] = command.clone();
            command[0]
                .as_str()
                .ok_or_else(|| invalid("Missing ACP command."))?
        };
        let (prompt, render_error) = match flow.render(self, id, attempt) {
            Ok(v) => (v["prompt"].as_str().unwrap().to_owned(), None),
            Err(e)
                if matches!(
                    e.body["error"]["code"].as_str(),
                    Some("template_render_error" | "template_parse_error")
                ) =>
            {
                (String::new(), Some(e))
            }
            Err(e) => return Err(e),
        };
        let prompt = if let Some(mask) = runner.masker {
            mask.mask_str(&prompt)
        } else {
            prompt
        };
        let task = if last.is_null() {
            self.create(issue["title"].as_str().unwrap())?["id"].clone()
        } else {
            last["task"].clone()
        };
        if let Some(run) = last["run"].as_i64() {
            self.db
                .execute("UPDATE todo_runs SET due_ms=NULL WHERE run=?", [run])
                .map_err(failure)?;
        }
        self.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,workspace,prompt,task)
 VALUES(?,?,?,?,?,?,'running',?,?,?,?)",params![id,rev,ctx.owner,role,agent,attempt,now(),workspace.to_str(),prompt,task.as_str()]).map_err(failure)?;
        let run = self.db.last_insert_rowid();
        self.run_event(run, ctx.actor, "todo.run", json!({"status":"claimed"}))?;
        Ok(Claim {
            run,
            id,
            revision: rev,
            role,
            attempt,
            workspace,
            prompt,
            render_error,
            plan,
        })
    }
    pub(super) fn complete(
        &self,
        run: i64,
        status: &str,
        output: &str,
        due: Option<i64>,
        actor: &Value,
    ) -> Result<()> {
        let mut detail = json!({"status":status,"due_ms":due});
        if matches!(
            status,
            "failed" | "retry" | "interrupted" | "stopped" | "blocked"
        ) {
            detail["reason"] = json!(output.chars().take(512).collect::<String>());
        }
        self.run_event(run, actor, "todo.result", detail)?;
        self.db
            .execute(
                "UPDATE todo_runs SET status=?,output=?,finished_ms=?,due_ms=? WHERE run=?",
                params![status, output, now(), due, run],
            )
            .map_err(failure)?;
        Ok(())
    }
}
