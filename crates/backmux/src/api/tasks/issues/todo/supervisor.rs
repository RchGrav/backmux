//! Single writer per project. Broker subscriptions, journal changes and
//! workflow edits share the same wait, bounded by retry and turn deadlines.
mod cleanup;
pub(super) use cleanup::lifecycle;
mod drive;
mod native_runner;
mod remote;
pub(super) use remote::forward;
mod hooks;
use super::{queue::Claim, workflow::Limits, *};
use crate::{
    api::{Config, EventReader, Host},
    events::{DirWatcher, Notification},
};
use std::time::{Duration, Instant};

fn report(data: &Value) -> Option<&str> {
    let text = data["text"].as_str()?;
    let start = match data.get("final_message_start") {
        Some(n) => usize::try_from(n.as_u64()?).ok()?,
        None => 0,
    };
    text.get(start..).map(str::trim)
}

pub(super) struct Context<'a> {
    pub path: &'a Path,
    pub cwd: PathBuf,
    pub project: &'a Project,
    pub actor: &'a Value,
    pub owner: String,
    pub skills: Value,
    pub args: &'a Value,
}
impl Context<'_> {
    fn stopped(&self, j: &Journal) -> Result<bool> {
        j.db.query_row("SELECT stop FROM todo_control WHERE singleton=1", [], |r| {
            r.get(0)
        })
        .map_err(failure)
    }
    fn update(&self, run: i64, status: &str, msg: &str, due: Option<i64>) -> Result<()> {
        let j = open(self.path, false)?;
        j.transaction(|| j.complete(run, status, msg, due, self.actor))
    }
}
// Call outside journal locks. Failure to enrich or write a diagnostic must
// never turn a successful attempt into a retry.
fn log_issue(c: &Context, id: i64, run: i64, host: Option<&str>, action: &str, e: &Reply) {
    use std::io::Write;
    let session: Option<String> = if run == 0 {
        None
    } else {
        open(c.path, false).ok().and_then(|j| {
            j.db.query_row("SELECT session FROM todo_runs WHERE run=?", [run], |r| {
                r.get(0)
            })
            .ok()
        })
    };
    let _ = writeln!(
        std::io::stderr(),
        "backmux todo · {}",
        json!({"issue_id":id,"issue_identifier":format!("BM-{id}"),"session_id":session,"run":(run!=0).then_some(run),"worker_host":host,"action":action,"outcome":"error","reason":e.body["error"]["message"]})
    );
}
fn error(e: impl std::fmt::Display) -> Reply {
    Reply::fail("todo_runner", &e.to_string(), "todo.run")
}
fn call(host: &mut Host, name: &str, args: Value) -> Result<Value> {
    let r = host
        .call(name, args, Some(matches!(name, "agent.prompt" | "wait")))
        .map_err(error)?;
    if r.body["status"] == "ok" || r.body["status"] == "accepted" {
        Ok(r.body["data"].clone())
    } else {
        Err(r)
    }
}
fn terminate(host: &mut Host, execution: &Value) -> Result<()> {
    if execution.is_null() {
        return Ok(());
    }
    match call(host, "process.stop", json!({"target":execution})) {
        Ok(_) => Ok(()),
        Err(r)
            if matches!(
                r.body["error"]["code"].as_str(),
                Some("run_changed" | "ended")
            ) =>
        {
            Ok(())
        }
        Err(_) => Err(error(
            "Cannot confirm broker termination. Inspect todo.runs before restarting.",
        )),
    }
}

enum Exit {
    Cancelled,
    Blocked(String),
    Finished(String),
}
struct Live {
    remote: Option<remote::Remote>,
    prepared: bool,
    jobs: hooks::Jobs,
    tracker: workflow::Tracker,
    flow: std::sync::Arc<workflow::Flow>,
    blocked: bool,
    read_ms: u64,
    claim: Claim,
    host: Host,
    execution: Value,
    reader: Option<EventReader>,
    started: Instant,
    progress: Instant,
    turn: i64,
    limits: Limits,
}
impl Live {
    fn begin(&mut self, c: &Context, wake: &Notification) -> Result<()> {
        let created = if let Some(host) = self.claim.plan["host"].as_str().map(str::to_owned) {
            let (remote, created) = remote::Remote::prepare(c, &mut self.claim, &self.flow, &host)?;
            self.remote = Some(remote);
            created
        } else {
            workspace::prepare(
                c.project,
                &self.claim.workspace,
                c.path,
                self.claim.id,
                self.claim.revision,
            )?
        };
        self.check(c)?;
        self.setup(c, wake, created)
    }
    fn agent(&mut self, c: &Context, wake: &Notification) -> Result<()> {
        if self.claim.plan["runner"] == "native" {
            return native_runner::launch(self, c, wake);
        }
        self.check(c)?;
        if let Some(remote) = &mut self.remote {
            remote.serve(c, self.claim.run, self.host.config.clone())?;
        } else {
            workspace::validate(c.path, &self.claim.workspace)?;
            skills::deploy(&self.claim.workspace, &c.skills)?;
        }
        let plan = serde_json::from_value(self.claim.plan.clone()).map_err(error)?;
        let receipt = json!(self.host.launch_session(plan, true)?);
        self.execution = receipt["execution"].clone();
        let id = self.claim.run;
        open(c.path, false)?.execution_started(id, c.actor, &self.execution)?;
        let meta = call(
            &mut self.host,
            "agent.attach",
            json!({"broker":receipt["broker"],"read_timeout_ms":self.read_ms}),
        )?;
        open(c.path, false)?.session_started(id, c.actor, meta["session"].as_str())?;
        self.check(c)?;
        let rendered = self
            .flow
            .render_issue(self.claim.issue.take(), self.claim.attempt)?;
        let prompt = self
            .host
            .masker
            .mask_str(rendered["prompt"].as_str().unwrap());
        open(c.path, false)?.run_prompt(id, &prompt)?;
        self.prompt(c, wake, &prompt)
    }
    fn check(&self, c: &Context) -> Result<()> {
        let j = open(c.path, false)?;
        if c.stopped(&j)? || !j.eligible(self.claim.id, &self.tracker)? {
            return Err(Reply::fail(
                "todo_ineligible",
                "Issue no longer eligible or supervisor stopped.",
                "todo.run",
            ));
        }
        Ok(())
    }
    fn prompt(&mut self, c: &Context, wake: &Notification, text: &str) -> Result<()> {
        // Write intent first. An interrupted submission must never be replayed.
        self.record(c, "turn", &self.execution, Some(text))?;
        self.host.background_timeout = self.remote.is_none().then(|| {
            Duration::from_millis(self.limits.turn_timeout_ms as u64) + Duration::from_secs(5)
        });
        let data = call(
            &mut self.host,
            "agent.prompt",
            json!({"broker":self.execution["process"],"text":text}),
        )?;
        self.turn += 1;
        self.listen(wake, &data)
    }
    fn listen(&mut self, wake: &Notification, data: &Value) -> Result<()> {
        let pending = self
            .host
            .prepare_read("operation.read", json!({"id":data["id"]}))
            .map_err(error)?;
        self.reader = Some(pending.listen(wake.sender()).map_err(error)?);
        self.started = Instant::now();
        self.progress = self.started;
        Ok(())
    }
    // The local broker cannot infer a remote agent's liveness from silence.
    // The holder reports exit and the relay owns transport recovery.
    fn deadline(&self) -> Option<Instant> {
        if self.jobs.active() {
            return Some(self.jobs.deadline(self.started));
        }
        self.remote
            .is_none()
            .then(|| self.progress + Duration::from_millis(self.limits.turn_timeout_ms as u64))
    }
    fn read(&mut self, c: &Context, wake: &Notification) -> Result<Option<String>> {
        let reader = self.reader.as_mut().unwrap();
        while let Some(r) = reader.try_read().map_err(error)? {
            if r.body["status"] != "ok" {
                return Err(r);
            }
            self.progress = Instant::now();
            if let Err(e) = snapshot::observe(c.path, self.claim.run, &r.body["data"]["events"]) {
                log_issue(
                    c,
                    self.claim.id,
                    self.claim.run,
                    self.claim.plan["host"].as_str(),
                    "usage",
                    &e,
                );
            }
            if reader.is_finished() {
                let result = &r.body["data"]["result"];
                if self.jobs.active() {
                    return self.job_result(c, wake, result);
                }
                if self.claim.plan["runner"] == "native" {
                    return native_runner::handle_exit(self, c, result);
                }
                if matches!(
                    result["error"]["code"].as_str(),
                    Some(
                        "permission_required"
                            | "input_required"
                            | "approval_required"
                            | "elicitation_required"
                    )
                ) {
                    self.blocked = true;
                    let reason = result["error"]["message"]
                        .as_str()
                        .unwrap_or("Permission required.");
                    self.recorded(c, "blocked", reason)?;
                    return Ok(Some(reason.to_owned()));
                }
                if result["status"] != "ok" {
                    return Err(error(
                        result["error"]["message"]
                            .as_str()
                            .unwrap_or("ACP turn did not complete."),
                    ));
                }
                let msg = report(&result["data"]).unwrap_or_default();
                self.recorded(c, "ok", msg)?;
                if self.turn < self.limits.max_turns
                    && open(c.path, false)?.eligible(self.claim.id, &self.tracker)?
                {
                    self.check(c)?;
                    let prompt = format!(
                        include_str!(concat!(
                            env!("CARGO_MANIFEST_DIR"),
                            "/../../scripts/symphony_continuation.txt"
                        )),
                        turn_number = self.turn + 1,
                        max_turns = self.limits.max_turns
                    );
                    self.prompt(c, wake, &prompt)?;
                    return Ok(None);
                }
                return Ok(Some(msg.chars().take(16384).collect()));
            }
        }
        if self.deadline().is_some_and(|end| Instant::now() >= end) {
            return Err(error(if self.jobs.active() {
                "Hook deadline exceeded."
            } else {
                "ACP turn silence deadline exceeded."
            }));
        }
        Ok(None)
    }
    fn finish(&mut self, outcome: Result<String>, stopped: bool) -> Result<Exit> {
        terminate(&mut self.host, &self.execution)?;
        self.execution = Value::Null;
        if stopped {
            Ok(Exit::Cancelled)
        } else if self.blocked {
            outcome.map(Exit::Blocked)
        } else {
            outcome.map(Exit::Finished)
        }
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        let _ = self.end_job();
        if !self.execution.is_null() {
            let _ = terminate(&mut self.host, &self.execution);
        }
        self.host.close();
    }
}

fn recover(c: &Context, cfg: &Config) -> Result<()> {
    let pending = {
        let j = open(c.path, false)?;
        j.db.execute(
            "UPDATE todo_runs SET due_ms=NULL WHERE due_ms IS NOT NULL",
            [],
        )
        .map_err(failure)?;
        let mut q =
            j.db.prepare("SELECT run,execution FROM todo_runs WHERE status='running'")
                .map_err(failure)?;
        let rows = q
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(failure)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failure)?
    };
    for (run, execution) in pending {
        let job:Option<String>=open(c.path,false)?.db.query_row(
            "SELECT execution FROM todo_steps WHERE run=? AND status='running' AND phase!='turn'",
            [run],|r|r.get(0)).optional().map_err(failure)?;
        for s in job.into_iter().chain(execution) {
            let mut host = Host::open(cfg.clone()).map_err(error)?;
            terminate(&mut host, &serde_json::from_str(&s).map_err(error)?)?;
        }
        open(c.path,false)?.db.execute("UPDATE todo_steps SET status='interrupted',finished_ms=? WHERE run=? AND status='running'",params![now(),run]).map_err(failure)?;
        c.update(
            run,
            "interrupted",
            "Previous supervisor exited. Reconciled recorded executions.",
            None,
        )?;
    }
    Ok(())
}

pub(super) fn run(
    r: &Runner<'_>,
    path: &Path,
    project: &Project,
    actor: &Value,
    args: &Value,
) -> Result<Value> {
    if args.get("harness").is_some() && args.get("command").is_some() {
        return Err(invalid("Select one ACP harness or command."));
    }
    if !r.config.control {
        return Err(error("Control access is required for supervision."));
    }
    let cfg = r.config;
    if !cfg.allows("stop") {
        return Err(error(
            "This host requires local process control for supervision.",
        ));
    }
    let cwd = workflow::cwd(r, project);
    let native_only = workflow::load(&project.root, &cwd, args)
        .map(|f| f.uses_native_only())
        .unwrap_or(false);
    if native_only {
        if !cfg.allows("run") {
            return Err(error("Native CLI runner requires process launch permission."));
        }
    } else if !r.config.allows("acp") {
        return Err(error("ACP control is required."));
    }
    let c = Context {
        path,
        cwd,
        project,
        actor,
        owner: format!("{:032x}", rand::random::<u128>()),
        skills: skills::plan(r, args)?,
        args,
    };
    let j = open(path, true)?;
    let _guard = lock(path)?;
    j.db.execute(
        "INSERT OR REPLACE INTO todo_control VALUES(1,?,0)",
        [&c.owner],
    )
    .map_err(failure)?;
    drop(j);
    let outcome = recover(&c, cfg).and_then(|_| drive::drive(&c, r, cfg));
    let j = open(path, false)?;
    j.db.execute(
        "UPDATE todo_control SET owner=NULL WHERE owner=?",
        [&c.owner],
    )
    .map_err(failure)?;
    outcome?;
    j.db.query_row("SELECT count(*),coalesce(sum(status='handoff'),0),coalesce(sum(status='failed'),0),coalesce(sum(status='stopped'),0),coalesce(sum(status='blocked'),0),coalesce(sum(status='continuation'),0) FROM todo_runs WHERE owner=?",[&c.owner],|row|Ok(json!({
 "supervisor":c.owner,"attempts":row.get::<_,i64>(0)?,"handoff":row.get::<_,i64>(1)?,
 "failed":row.get::<_,i64>(2)?,"stopped":row.get::<_,i64>(3)?,"blocked":row.get::<_,i64>(4)?,"continuation":row.get::<_,i64>(5)?
 }))).map_err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_final_message_after_progress() {
        for marker in ["TODO_BLOCKED", "TODO_CONTINUE"] {
            let last = format!("{marker} details");
            let data =
                json!({"text":format!("Progress…{last}"), "final_message_start":"Progress…".len()});
            let msg = report(&data).unwrap();
            assert_eq!(msg, last);
        }
        assert_eq!(report(&json!({"text":" done "})), Some("done"));
        assert_eq!(
            report(&json!({"text":"progress","final_message_start":8})),
            Some("")
        );
        assert_eq!(report(&json!({"text":"…","final_message_start":1})), None);
    }
}
