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
    pub(super) fn candidates(&self, tracker: &workflow::Tracker) -> Result<Vec<i64>> {
        let mut stmt = self.db.prepare("SELECT id,state FROM issues i LEFT JOIN todo_tickets t ON i.id=t.issue
 WHERE t.issue IS NOT NULL OR i.state='approved'
 ORDER BY CASE priority WHEN 'critical' THEN 1 WHEN 'high' THEN 2 WHEN 'normal' THEN 3 WHEN 'low' THEN 4 ELSE 5 END,
 (SELECT time_ms FROM issue_events e WHERE e.issue=i.id ORDER BY seq LIMIT 1),'BM-'||id").map_err(failure)?;
        let mut rows = stmt.query([]).map_err(failure)?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next().map_err(failure)? {
            let state: String = row.get(1).map_err(failure)?;
            if tracker.active(workflow::queue_state(&state))
                && tracker.in_scope(self, row.get(0).map_err(failure)?)?
            {
                ids.push(row.get(0).map_err(failure)?)
            }
        }
        Ok(ids)
    }
    pub(super) fn route(&self, id: i64, tracker: &workflow::Tracker) -> Result<Option<String>> {
        let state: Option<String> = self
            .db
            .query_row("SELECT state FROM issues WHERE id=?", [id], |r| r.get(0))
            .optional()
            .map_err(failure)?;
        if let Some(state) = state {
            if tracker.routes(self, id, &state)? {
                return Ok(Some(workflow::queue_state(&state).trim().to_lowercase()));
            }
        }
        Ok(None)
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
        let workspace = x["workspace"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(|| workspace::location(ctx.path, ctx.project, id, flow));
        let role = x["role"].as_str().unwrap_or("implementation").to_string();

        let mut plan = json!({"cwd":workspace});
        if let Some(host) = x["host"].as_str() {
            plan["host"] = json!(host);
        }
        if let Some(rr) = x["remote_root"].as_str() {
            plan["remote_root"] = json!(rr);
        }
        if let Some(repo) = x["remote_repo"].as_str() {
            plan["remote_repo"] = json!(repo);
        }
        if let Some(runner) = x["runner"].as_str() {
            plan["runner"] = json!(runner);
        }
        if let Some(agent_name) = x["agent_name"].as_str() {
            plan["agent_name"] = json!(agent_name);
        }
        if let Some(env) = x.get("env").filter(|v| v.is_object()) {
            plan["env"] = env.clone();
        }
        if let Some(target) = x["review_target"].as_str() {
            plan["review_target"] = json!(target);
        }
        for key in [
            "existing_agent",
            "workspace",
            "persona_id",
            "provider",
            "target_model",
            "reasoning_effort",
            "quota_pool",
            "selection_rationale",
            "escalated_from",
            "task_family",
            "complexity",
        ] {
            if let Some(s) = x[key].as_str() {
                plan[key] = json!(s);
            }
        }
        if let Some(ov) = x["operator_override"].as_bool() {
            plan["operator_override"] = json!(ov);
        }
        let agent = if let Some(name) = x["agent_name"].as_str() {
            if let Some(s) = x["harness"].as_str() {
                plan["harness"] = json!(s);
                if matches!(s, "codex" | "codex-acp") && plan["runner"] != "native" {
                    if let Some(config) = &flow.acp.codex_config {
                        plan["command"] =
                            json!(["@backmux-symphony-codex", json!(config).to_string()]);
                    }
                }
            }
            if let Some(cmd) = x.get("command").filter(|v| v.is_array()) {
                plan["command"] = cmd.clone();
            }
            name
        } else if let Some(s) = x["harness"].as_str() {
            plan["harness"] = json!(s);
            if matches!(s, "codex" | "codex-acp") && plan["runner"] != "native" {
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
        // Enrollment and the first run share the claim transaction. A failed
        // claim leaves the approval available to the next supervisor.
        if issue["state"] == "approved" {
            self.enroll(id)?;
            self.write_ticket(
                false,
                &json!({"id":id, "action":"state", "state":"Todo",
                        "note":format!("Claimed approved revision {rev}.")}),
                ctx.actor,
                false,
            )?;
        }
        let normalized = self.normalized(id, &flow.tracker)?;
        let task = if last.is_null() || last["task"].is_null() {
            self.create(issue["title"].as_str().unwrap())?["id"].clone()
        } else {
            last["task"].clone()
        };
        let started_ts = now();
        self.db.execute("INSERT INTO todo_runs(issue,revision,owner,role,agent,attempt,status,started_ms,workspace,prompt,task)
 VALUES(?,?,?,?,?,?,'running',?,?,?,?)",params![id,rev,ctx.owner,role,agent,attempt,started_ts,workspace.to_str(),"",task.as_str()]).map_err(failure)?;
        let run = self.db.last_insert_rowid();
        let _ = attribution::upsert_attempt(
            self,
            ctx.path.parent().and_then(|p| p.parent()),
            &attribution::AttemptRecordInput {
                issue: id,
                run: Some(run),
                persona_selector: x["persona_id"].as_str().map(str::to_string),
                role: Some(role.clone()),
                harness: Some(agent.to_string()),
                // Routing intent is not an observation of the running harness.
                metrics: Some(json!({"target_provider":x["provider"],
                    "target_model":x["target_model"],"target_effort":x["reasoning_effort"]})),
                task_family: x["task_family"].as_str().map(str::to_string),
                complexity: x["complexity"].as_str().map(str::to_string),
                started_ms: Some(started_ts),
                retries: Some(attempt),
                selection_rationale: x["selection_rationale"].as_str().map(str::to_string),
                escalated_from: x["escalated_from"].as_str().map(str::to_string),
                operator_override: x["operator_override"].as_bool(),
                ..Default::default()
            },
        );
        burn::seed_run_baseline(
            self,
            run,
            id,
            started_ts,
            &burn::UsageObservation {
                persona_id: x["persona_id"].as_str().map(str::to_string),
                harness: Some(agent.to_string()),
                quota_pool: burn::default_quota_pool(
                    x["quota_pool"].as_str(),
                    x["provider"].as_str(),
                    Some(agent),
                ),
                // Configured target is not evidence of the model that actually ran.
                ..Default::default()
            },
        );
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
        binding::finish(self, run, binding::now_ns())?;
        let fin_ts = now();
        self.db
            .execute(
                "UPDATE todo_runs SET status=?,output=?,finished_ms=?,due_ms=? WHERE run=?",
                params![status, output, fin_ts, due, run],
            )
            .map_err(failure)?;
        let att_outcome = if matches!(status, "failed" | "retry") {
            Some("failed")
        } else {
            None
        };
        let _ = self.db.execute(
            "UPDATE todo_attempts
             SET finished_ms=COALESCE(finished_ms, ?1),
                 outcome=CASE WHEN ?2 IS NOT NULL AND outcome='in_progress' THEN ?2 ELSE outcome END
             WHERE run=?3",
            params![fin_ts, att_outcome, run],
        );
        let _ = self.db.execute(
            "UPDATE todo_attempt_models SET ended_ms=?1
             WHERE attempt_id IN (SELECT attempt_id FROM todo_attempts WHERE run=?2)
               AND ended_ms IS NULL",
            params![fin_ts, run],
        );
        Ok(())
    }
}
