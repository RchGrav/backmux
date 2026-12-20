//! Workflow commands are managed jobs. Their exit waits and the ACP turns
//! use the same notification queue and execution-scoped cancellation.
use super::*;
use workflow::Hooks;

pub(super) struct Jobs {
    spec: Hooks,
    phase: &'static str,
    execution: Value,
    outcome: Option<(Result<String>, bool)>,
}
impl Jobs {
    pub fn new(spec: &Hooks) -> Self {
        Self {
            spec: spec.clone(),
            phase: "",
            execution: Value::Null,
            outcome: None,
        }
    }
    pub fn reload(&mut self, spec: &Hooks) {
        self.spec = spec.clone();
    }
    pub fn active(&self) -> bool {
        !self.execution.is_null()
    }
    pub fn deadline(&self, started: Instant) -> Instant {
        started + Duration::from_millis(self.spec.timeout_ms)
    }
}
impl Live {
    fn initialized(&self, c: &Context) -> Result<()> {
        if let Some(remote) = &self.remote {
            return remote.mark(c, "active");
        }
        workspace::mark(c.path, &self.claim.workspace, "active", None)
    }
    pub(super) fn setup(&mut self, c: &Context, wake: &Notification, created: bool) -> Result<()> {
        if created {
            if let Some(script) = self.jobs.spec.after_create.clone() {
                return self.job(c, wake, "after_create", script);
            }
            self.initialized(c)?;
        }
        self.before(c, wake)
    }
    fn before(&mut self, c: &Context, wake: &Notification) -> Result<()> {
        self.prepared = true;
        self.check(c)?;
        if let Some(script) = self.jobs.spec.before_run.clone() {
            return self.job(c, wake, "before_run", script);
        }
        self.agent(c, wake)
    }
    pub(super) fn finalizing(&self) -> bool {
        self.jobs.outcome.is_some()
    }
    fn job(
        &mut self,
        c: &Context,
        wake: &Notification,
        phase: &'static str,
        script: String,
    ) -> Result<()> {
        let plan = if let Some(worker) = &self.remote {
            remote::hook(
                &worker.host,
                &self.claim.workspace,
                self.claim.id,
                &script,
                &c.project.root,
            )?
        } else {
            workspace::validate(c.path, &self.claim.workspace)?;
            json!({
                "mode":"job","argv":["/bin/sh","-lc",script],"cwd":self.claim.workspace,
                "env":{"BACKMUX_PROJECT_ROOT":c.project.root,"BACKMUX_TODO_ID":self.claim.id.to_string(),"BACKMUX_TODO_ROLE":self.claim.role}
            })
        };
        let result = call(&mut self.host, "process.launch", plan)?;
        self.jobs.execution = result["execution"].clone();
        self.jobs.phase = phase;
        self.record(c, phase, &self.jobs.execution, None)?;
        self.host.background_timeout =
            Some(Duration::from_millis(self.jobs.spec.timeout_ms) + Duration::from_secs(5));
        let wait = call(
            &mut self.host,
            "wait",
            json!({"target":self.jobs.execution,
             "when":{"exit":true,"timeout_ms":self.jobs.spec.timeout_ms}}),
        )?;
        self.listen(wake, &wait)
    }
    pub(super) fn record(
        &self,
        c: &Context,
        phase: &str,
        execution: &Value,
        prompt: Option<&str>,
    ) -> Result<()> {
        open(c.path,false)?.db.execute(
            "INSERT INTO todo_steps(run,phase,started_ms,execution,prompt,status) VALUES(?,?,?,?,?,'running')",
            params![self.claim.run,phase,now(),execution.to_string(),prompt]).map_err(failure)?;
        Ok(())
    }
    pub(super) fn recorded(&self, c: &Context, status: &str, output: &str) -> Result<()> {
        open(c.path,false)?.db.execute(
            "UPDATE todo_steps SET status=?,finished_ms=?,output=? WHERE run=? AND status='running'",
            params![status,now(),output,self.claim.run]).map_err(failure)?;
        Ok(())
    }
    pub(super) fn end_job(&mut self) -> Result<()> {
        if self.jobs.active() {
            terminate(&mut self.host, &self.jobs.execution)?;
            self.jobs.execution = Value::Null;
        }
        Ok(())
    }
    pub(super) fn job_result(
        &mut self,
        c: &Context,
        wake: &Notification,
        result: &Value,
    ) -> Result<Option<String>> {
        if result["status"] != "ok" || result["data"]["exit_code"] != 0 {
            return Err(error(format!(
                "{} hook failed. Check the execution in todo.runs.",
                self.jobs.phase
            )));
        }
        self.jobs.execution = Value::Null;
        self.recorded(c, "ok", "exit 0")?;
        match self.jobs.phase {
            "after_create" => {
                self.initialized(c)?;
                self.before(c, wake)?;
            }
            "before_run" => self.agent(c, wake)?,
            _ => return Ok(Some(String::new())),
        }
        Ok(None)
    }
    // A failing post-run hook is evidence. It must never replay completed agent work.
    pub(super) fn settle(
        &mut self,
        c: &Context,
        wake: &Notification,
        mut result: Result<String>,
        mut stop: bool,
    ) -> Result<Option<Exit>> {
        // The tracker or stop command can win the race with the control
        // message while the worker is preparing a checkout or attaching.
        stop |= result
            .as_ref()
            .is_err_and(|e| e.body["error"]["code"] == "todo_ineligible");
        self.end_job()?;
        if stop {
            self.recorded(c, "stopped", "Cancelled by supervisor.")?;
        } else if let Err(e) = &result {
            self.recorded(
                c,
                "failed",
                e.body["error"]["message"]
                    .as_str()
                    .unwrap_or("Step failed."),
            )?;
        }
        if !self.prepared && (stop || result.is_err()) {
            if let Some(worker) = &self.remote {
                if self.jobs.phase == "after_create" {
                    worker.remove(c)?;
                }
            } else if self.claim.plan["host"].is_null() {
                workspace::failed_creation(c.path, &self.claim.workspace)?;
            }
        }
        if let Some(outcome) = self.jobs.outcome.take() {
            (result, stop) = outcome;
        } else if self.prepared && self.jobs.phase != "after_run" {
            if let Some(script) = self.jobs.spec.after_run.clone() {
                terminate(&mut self.host, &self.execution)?;
                self.execution = Value::Null;
                self.jobs.outcome = Some((result, stop));
                match self.job(c, wake, "after_run", script) {
                    Ok(()) => return Ok(None),
                    Err(_) => {
                        self.end_job()?;
                        self.recorded(c, "failed", "Cannot launch after_run.")?;
                        (result, stop) = self.jobs.outcome.take().unwrap();
                    }
                }
            }
        }
        self.finish(result, stop).map(Some)
    }
}
