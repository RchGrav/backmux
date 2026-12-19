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
    pub issue: Value,
    pub plan: Value,
}
pub(super) enum Choice {
    Start(i64, i64),
    Wait(i64),
    Empty,
}

impl Journal {
    pub(super) fn worker_host(&self, run: i64) -> Result<Value> {
        Ok(json!(self
            .db
            .query_row("SELECT host FROM todo_hosts WHERE run=?", [run], |r| r
                .get::<_, String>(
                0
            ))
            .optional()
            .map_err(failure)?))
    }
    pub(super) fn last(&self, id: i64, rev: i64) -> Result<Value> {
        self.db.query_row("SELECT run,status,role,attempt,due_ms,task,agent,started_ms,finished_ms,owner FROM todo_runs
 WHERE issue=? AND revision=? ORDER BY run DESC LIMIT 1",params![id,rev],|r|Ok(json!({
 "owner":r.get::<_,String>(9)?,"run":r.get::<_,i64>(0)?,"status":r.get::<_,String>(1)?,"role":r.get::<_,String>(2)?,
 "attempt":r.get::<_,i64>(3)?,"due_ms":r.get::<_,Option<i64>>(4)?,"task":r.get::<_,Option<String>>(5)?,
 "agent":r.get::<_,String>(6)?,"started_ms":r.get::<_,i64>(7)?,"finished_ms":r.get::<_,Option<i64>>(8)?
 }))).optional().map_err(failure).map(Option::unwrap_or_default)
    }
    pub(super) fn choose(
        &self,
        dispatch_ready: bool,
        flow: &workflow::Flow,
        slots: bool,
        owner: &str,
    ) -> Result<Choice> {
        let mut stmt=self.db.prepare("SELECT id,revision,state FROM issues i JOIN todo_tickets t ON i.id=t.issue
 ORDER BY CASE priority WHEN 'critical' THEN 1 WHEN 'high' THEN 2 WHEN 'normal' THEN 3 WHEN 'low' THEN 4 ELSE 5 END,
 (SELECT time_ms FROM issue_events e WHERE e.issue=i.id ORDER BY seq LIMIT 1),'BM-'||id").map_err(failure)?;
        let mut next: Option<i64> = None;
        let mut rows = stmt.query([]).map_err(failure)?;
        while let Some(row) = rows.next().map_err(failure)? {
            let id: i64 = row.get(0).map_err(failure)?;
            let rev: i64 = row.get(1).map_err(failure)?;
            let state: String = row.get(2).map_err(failure)?;
            let last = self.last(id, rev)?;
            if last["status"] == "running" {
                continue;
            }
            let same = last["owner"] == owner;
            let due = last["due_ms"].as_i64().filter(|_| same);
            if let Some(ms) = due {
                if ms > now() {
                    next = Some(ms.min(next.unwrap_or(i64::MAX)));
                    continue;
                }
            } else if !dispatch_ready {
                continue;
            }
            if !flow.tracker.routes(self, id, &state)? {
                if same && last["due_ms"].is_number() {
                    self.db
                        .execute(
                            "UPDATE todo_runs SET due_ms=NULL,status=CASE WHEN status='continuation' THEN 'handoff' ELSE status END WHERE run=?",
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
            if same && due.is_none() && matches!(last["status"].as_str(), Some("blocked")) {
                continue;
            }
            let mut attempt = 0;
            if let Some(ms) = due {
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

    // A worker can move its own ticket to review just before sending its
    // final reply. Drain that turn. An external transition cancels immediately.
    pub(super) fn keep_running(&self, id: i64, tracker: &workflow::Tracker) -> Result<bool> {
        if self.eligible(id, tracker)? {
            return Ok(true);
        }
        let row = self
            .db
            .query_row(
                "SELECT r.execution,e.actor FROM todo_runs r JOIN issue_events e ON e.issue=r.issue
            WHERE r.issue=? AND r.status='running' ORDER BY e.seq DESC LIMIT 1",
                [id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(failure)?;
        let Some((Some(execution), actor)) = row else {
            return Ok(false);
        };
        let execution: Value =
            serde_json::from_str(&execution).map_err(|_| invalid("Invalid stored JSON."))?;
        let actor: Value =
            serde_json::from_str(&actor).map_err(|_| invalid("Invalid stored JSON."))?;
        Ok(actor["process"].is_string() && actor["process"] == execution["process"])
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
    ) -> Result<Claim> {
        let issue = self.summary(id)?;
        let rev = issue["revision"].as_i64().unwrap();
        let last = self.last(id, rev)?;
        let workspace = workspace::location(ctx.path, ctx.project, id, flow);
        let role = String::from("implementation");

        let mut plan = json!({"cwd":workspace});
        if let Some(host) = x["host"].as_str() {
            plan["host"] = json!(host);
        }
        let agent = if let Some(s) = x["harness"].as_str() {
            plan["harness"] = json!(s);
            if matches!(s, "codex" | "codex-acp") {
                if let Some(config) = &flow.acp.codex_config {
                    plan["command"] = json!(["@backmux-symphony-codex", json!(config).to_string()]);
                }
            }
            s
        } else {
            let command = &x["command"];
            plan["command"] = command.clone();
            command[0]
                .as_str()
                .ok_or_else(|| invalid("Missing ACP command."))?
        };
        let normalized = self.normalized(id, &flow.tracker)?;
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
 VALUES(?,?,?,?,?,?,'running',?,?,?,?)",params![id,rev,ctx.owner,role,agent,attempt,now(),workspace.to_str(),"",task.as_str()]).map_err(failure)?;
        let run = self.db.last_insert_rowid();
        if let Some(host) = x["host"].as_str() {
            self.db
                .execute("INSERT INTO todo_hosts VALUES(?,?)", params![run, host])
                .map_err(failure)?;
            self.db
                .execute("UPDATE todo_runs SET workspace=NULL WHERE run=?", [run])
                .map_err(failure)?;
        }
        self.run_event(run, ctx.actor, "todo.run", json!({"status":"claimed"}));
        Ok(Claim {
            run,
            id,
            revision: rev,
            role,
            attempt,
            workspace,
            issue: normalized,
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
        self.run_event(run, actor, "todo.result", detail);
        self.db
            .execute(
                "UPDATE todo_runs SET status=?,output=?,finished_ms=?,due_ms=? WHERE run=?",
                params![status, output, now(), due, run],
            )
            .map_err(failure)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_and_retry_slot_exhaustion() {
        let root = Path::new("/missing-backmux-test");
        let j = open(&root.join("journal"), false).unwrap();
        let actor = json!({"id":"tester"});
        for priority in ["low", "critical", "high"] {
            j.write_ticket(
                true,
                &json!({"title":"Test","priority":priority}),
                &actor,
                true,
            )
            .unwrap();
        }
        let flow = workflow::load(root, root, &json!({"workflow":"builtin"})).unwrap();
        assert!(matches!(
            j.choose(true, &flow, true, "owner").unwrap(),
            Choice::Start(2, 0)
        ));
        j.db.execute("INSERT INTO todo_control VALUES(1,'owner',0)", [])
            .unwrap();
        j.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,due_ms)
            VALUES(2,0,'owner','implementation','test',0,'continuation',1,1)",[]).unwrap();
        let start = now();
        let Choice::Wait(due) = j.choose(false, &flow, false, "owner").unwrap() else {
            panic!("missing retry");
        };
        assert!(due >= start + 20_000 && due <= now() + 20_000);
        let data = j.snapshot(json!({})).unwrap();
        let entry = &data["retrying"][0];
        assert_eq!(entry["attempt"], 2);
        assert_eq!(entry["error"], "no available orchestrator slots");
        assert_eq!(entry["issue_identifier"], "BM-2");
        assert_eq!(entry["due_at_ms"], due);
        assert_eq!(flow.limits.backoff(999), 300_000);
        assert!(matches!(
            j.choose(true, &flow, true, "owner").unwrap(),
            Choice::Start(3, 0)
        ));
        j.db.execute("UPDATE todo_runs SET due_ms=1", []).unwrap();
        assert!(matches!(
            j.choose(false, &flow, true, "owner").unwrap(),
            Choice::Start(2, 2)
        ));
    }
}
