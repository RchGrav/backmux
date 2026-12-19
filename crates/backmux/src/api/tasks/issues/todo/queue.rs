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
    Start(i64, String, i64),
    Wait(i64),
    Empty,
}

impl Journal {
    pub(super) fn last(&self, id: i64, rev: i64) -> Result<Value> {
        self.db.query_row("SELECT run,status,role,attempt,due_ms,task,agent,started_ms,finished_ms FROM todo_runs
 WHERE issue=? AND revision=? ORDER BY run DESC LIMIT 1",params![id,rev],|r|Ok(json!({
 "run":r.get::<_,i64>(0)?,"status":r.get::<_,String>(1)?,"role":r.get::<_,String>(2)?,
 "attempt":r.get::<_,i64>(3)?,"due_ms":r.get::<_,Option<i64>>(4)?,"task":r.get::<_,Option<String>>(5)?,
 "agent":r.get::<_,String>(6)?,"started_ms":r.get::<_,i64>(7)?,"finished_ms":r.get::<_,Option<i64>>(8)?
 }))).optional().map_err(failure).map(Option::unwrap_or_default)
    }
    pub(super) fn retry(&self, id: i64, who: &Value) -> Result<Value> {
        let issue = self.summary(id)?;
        let last = self.last(id, issue["revision"].as_i64().unwrap())?;
        if issue["state"] != "in-progress"
            || last["due_ms"] == 0
            || !matches!(
                last["status"].as_str(),
                Some("failed" | "stopped" | "handoff" | "interrupted")
            )
        {
            return Err(invalid("Retry a finished run on an in-progress issue."));
        }
        if self.blocked(id)? {
            return Err(invalid("Resolve open dependencies first."));
        }
        self.db
            .execute(
                "UPDATE todo_runs SET due_ms=0 WHERE run=?",
                [last["run"].as_i64().unwrap()],
            )
            .map_err(failure)?;
        self.record_issue(
            "issue.update",
            &json!({"id":id,"action":"comment","note":"Queued another attempt."}),
            who,
            false,
        )?;
        Ok(json!({"id":id,"queued":true}))
    }
    pub(super) fn choose(&self, x: &Value, flow: &workflow::Flow, slots: bool) -> Result<Choice> {
        let mut stmt=self.db.prepare("SELECT id,revision,state FROM issues WHERE state IN ('approved','in-progress')
 AND (?1 IS NULL OR id=?1) ORDER BY CASE priority WHEN 'critical' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END,id").map_err(failure)?;
        let mut next = None;
        let mut rows = stmt.query([x["id"].as_i64()]).map_err(failure)?;
        while let Some(row) = rows.next().map_err(failure)? {
            let (id, rev, state): (i64, i64, String) = (
                row.get(0).map_err(failure)?,
                row.get(1).map_err(failure)?,
                row.get(2).map_err(failure)?,
            );
            if self.blocked(id)? || !flow.tracker.routes(self, id, &state)? {
                continue;
            }
            let last = self.last(id, rev)?;
            let mut room = slots;
            // An approved issue moves to in-progress as part of claiming it.
            // Account for both the candidate state and the resulting live state.
            for key in [state.as_str(), "in-progress"] {
                if let Some(cap) = flow
                    .limits
                    .max_concurrent_agents_by_state
                    .get(key)
                    .and_then(Value::as_i64)
                {
                    let count: i64 = self
                        .db
                        .query_row(
                            "SELECT count(*) FROM todo_runs WHERE status='running'",
                            [],
                            |r| r.get(0),
                        )
                        .map_err(failure)?;
                    room &= count < cap;
                }
            }
            if room && state == "approved" && last.is_null() {
                return Ok(Choice::Start(id, "implementation".into(), 1));
            }
            let Some(due) = last["due_ms"].as_i64() else {
                continue;
            };
            if due > now() {
                next = Some(due.min(next.unwrap_or(i64::MAX)));
                continue;
            }
            if !room {
                if due != 0 {
                    let later = now() + 1000.min(flow.limits.max_retry_backoff_ms);
                    self.db
                        .execute(
                            "UPDATE todo_runs SET due_ms=? WHERE run=?",
                            params![later, last["run"].as_i64()],
                        )
                        .map_err(failure)?;
                    self.db
                        .execute(
                            "INSERT OR REPLACE INTO todo_waits VALUES(?,?)",
                            params![last["run"].as_i64(), "no available orchestrator slots"],
                        )
                        .map_err(failure)?;
                    next = Some(later.min(next.unwrap_or(i64::MAX)));
                }
                continue;
            }
            let (role, attempt) = match last["status"].as_str() {
                Some("ready-review") => ("review", 1),
                Some("continuation") => (
                    last["role"].as_str().unwrap(),
                    last["attempt"].as_i64().unwrap() + 1,
                ),
                Some("retry") => (
                    last["role"].as_str().unwrap(),
                    last["attempt"].as_i64().unwrap() + 1,
                ),
                _ if due == 0 => ("implementation", 1),
                _ => continue,
            };
            if role == "review" && x.get("reviewer").is_none() && x.get("review_command").is_none()
            {
                continue;
            }
            return Ok(Choice::Start(id, role.into(), attempt));
        }
        Ok(next.map(Choice::Wait).unwrap_or(Choice::Empty))
    }
    pub(super) fn eligible(&self, id: i64, rev: i64) -> Result<bool> {
        let issue = self.summary(id)?;
        Ok(issue["state"] == "in-progress" && issue["revision"] == rev && !self.blocked(id)?)
    }
    pub(super) fn claim(
        &self,
        id: i64,
        role: String,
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
        let review = role == "review";

        let mut plan = json!({"cwd":workspace});
        let agent = if let Some(s) = x[if review { "reviewer" } else { "harness" }].as_str() {
            plan["harness"] = json!(s);
            s
        } else {
            let command = &x[if review { "review_command" } else { "command" }];
            plan["command"] = command.clone();
            command[0]
                .as_str()
                .ok_or_else(|| invalid("Missing ACP command."))?
        };
        let (prompt, render_error) = match flow.render(self, id, &role, attempt - 1) {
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
        if issue["state"] == "approved" {
            self.record_issue(
                "issue.update",
                &json!({"id":id,"action":"start","note":format!("Started {role} with {agent}.")}),
                ctx.actor,
                false,
            )?;
        }
        if let Some(run) = last["run"].as_i64() {
            self.db
                .execute("UPDATE todo_runs SET due_ms=NULL WHERE run=?", [run])
                .map_err(failure)?;
        }
        self.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,workspace,prompt,task)
 VALUES(?,?,?,?,?,?,'running',?,?,?,?)",params![id,rev,ctx.owner,role,agent,attempt,now(),workspace.to_str(),prompt,task.as_str()]).map_err(failure)?;
        let run = self.db.last_insert_rowid();
        self.event(
            task.as_str().unwrap(),
            ctx.actor["id"].as_str().unwrap(),
            "todo.run",
            &json!({"issue":id,"run":run,"role":role,"attempt":attempt}),
        )?;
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
        let (id, role, task, execution): (i64, String, String, Option<String>) = self
            .db
            .query_row(
                "SELECT issue,role,task,execution FROM todo_runs WHERE run=? AND status='running'",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(failure)?;
        let detail = json!({"issue":id,"run":run,"role":role,"status":status,"execution":execution.and_then(|s|serde_json::from_str::<Value>(&s).ok())});
        self.event(&task, actor["id"].as_str().unwrap(), "todo.result", &detail)?;
        let note = format!(
            "Run {run} · {role} · {status}\n{}",
            output.chars().take(3800).collect::<String>()
        );
        self.record_issue(
            "issue.update",
            &json!({"id":id,"action":"comment","note":note}),
            actor,
            false,
        )?;
        self.db
            .execute(
                "UPDATE todo_runs SET status=?,output=?,finished_ms=?,due_ms=? WHERE run=?",
                params![status, output, now(), due, run],
            )
            .map_err(failure)?;
        Ok(())
    }
}
