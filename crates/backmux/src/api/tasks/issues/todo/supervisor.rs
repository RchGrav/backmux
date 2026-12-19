//! Single writer per project. Broker subscriptions, journal changes and
//! workflow edits share the same wait, bounded by retry and turn deadlines.
mod hooks;
use super::{
    queue::{Choice, Claim},
    workflow::Limits,
    *,
};
use crate::{
    api::{Config, EventReader, Host},
    events::{DirWatcher, Notification},
};
use std::time::{Duration, Instant};

pub(super) struct Context<'a> {
    pub path: &'a Path,
    pub project: &'a Project,
    pub actor: &'a Value,
    pub owner: String,
    pub skills: Value,
    pub args: &'a Value,
}
impl Context<'_> {
    fn review(&self) -> bool {
        self.args.get("reviewer").is_some() || self.args.get("review_command").is_some()
    }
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

struct Live {
    jobs: hooks::Jobs,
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
        let created = workspace::prepare(c.project, &self.claim.workspace)?;
        skills::deploy(&self.claim.workspace, &c.skills)?;
        self.check(c)?;
        self.setup(c, wake, created)
    }
    fn agent(&mut self, c: &Context, wake: &Notification) -> Result<()> {
        self.check(c)?;
        let receipt = call(&mut self.host, "agent.start", self.claim.plan.clone())?;
        self.execution = receipt["execution"].clone();
        let id = self.claim.run;
        open(c.path, false)?
            .db
            .execute(
                "UPDATE todo_runs SET execution=? WHERE run=?",
                params![self.execution.to_string(), id],
            )
            .map_err(failure)?;
        let meta = call(
            &mut self.host,
            "agent.attach",
            json!({"broker":receipt["broker"]}),
        )?;
        open(c.path, false)?
            .db
            .execute(
                "UPDATE todo_runs SET session=? WHERE run=?",
                params![meta["session"].as_str(), id],
            )
            .map_err(failure)?;
        self.check(c)?;
        self.prompt(c, wake, &self.claim.prompt.clone())
    }
    fn check(&self, c: &Context) -> Result<()> {
        let j = open(c.path, false)?;
        if c.stopped(&j)? || !j.eligible(self.claim.id, self.claim.revision)? {
            return Err(error("Issue no longer eligible."));
        }
        Ok(())
    }
    fn prompt(&mut self, c: &Context, wake: &Notification, text: &str) -> Result<()> {
        // Write intent first. An interrupted submission must never be replayed.
        self.record(c, "turn", &self.execution, Some(text))?;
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
    fn deadline(&self) -> Instant {
        if self.jobs.active() {
            return self.jobs.deadline(self.started);
        }
        (self.started + Duration::from_millis(self.limits.turn_timeout_ms as u64))
            .min(self.progress + Duration::from_millis(self.limits.stall_timeout_ms as u64))
    }
    fn read(&mut self, c: &Context, wake: &Notification) -> Result<Option<String>> {
        let reader = self.reader.as_mut().unwrap();
        while let Some(r) = reader.try_read().map_err(error)? {
            if r.body["status"] != "ok" {
                return Err(r);
            }
            self.progress = Instant::now();
            if reader.is_finished() {
                let result = &r.body["data"]["result"];
                if self.jobs.active() {
                    return self.job_result(c, wake, result);
                }
                if result["status"] != "ok" {
                    return Err(error(
                        result["error"]["message"]
                            .as_str()
                            .unwrap_or("ACP turn did not complete."),
                    ));
                }
                let msg = result["data"]["text"].as_str().unwrap_or("").trim();
                if msg.is_empty() || result["data"]["truncated"] == true {
                    return Err(error("Missing or truncated ACP report."));
                }
                self.recorded(c, "ok", msg)?;
                if msg.starts_with("TODO_CONTINUE") && self.turn < self.limits.max_turns {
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
        if Instant::now() >= self.deadline() {
            return Err(error(if self.jobs.active() {
                "Hook deadline exceeded."
            } else {
                "ACP turn or inactivity deadline exceeded."
            }));
        }
        Ok(None)
    }
    fn finish(&mut self, c: &Context, outcome: Result<String>, stopped: bool) -> Result<()> {
        terminate(&mut self.host, &self.execution)?;
        self.execution = Value::Null;
        let (status, msg, due) = match outcome {
            _ if stopped => (
                "stopped",
                "Supervisor stopped or issue eligibility changed.".into(),
                None,
            ),
            Ok(s) if s.starts_with("TODO_BLOCKED") || s.starts_with("TODO_CONTINUE") => {
                ("failed", s, None)
            }
            Ok(s) if self.claim.role == "implementation" && c.review() => {
                ("ready-review", s, Some(now()))
            }
            Ok(s) => ("handoff", s, None),
            Err(e) => {
                let msg = e.body["error"]["message"]
                    .as_str()
                    .unwrap_or("ACP attempt failed.")
                    .to_owned();
                if self.claim.attempt < self.limits.max_attempts {
                    let delay = (10000_i64 << (self.claim.attempt - 1))
                        .min(self.limits.max_retry_backoff_ms);
                    ("retry", msg, Some(now() + delay))
                } else {
                    ("failed", msg, None)
                }
            }
        };
        c.update(self.claim.run, status, &msg, due)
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
            "Previous supervisor exited. Check workspace and broker history before retrying.",
            None,
        )?;
    }
    Ok(())
}

fn current(c: &Context) -> Result<workflow::Flow> {
    let flow = workflow::load(&c.project.root, c.args)?;
    if flow.hooks.configured() && c.args["hooks"] != true {
        return Err(invalid(
            "Review the workflow shell hooks. Pass --hooks to authorize them.",
        ));
    }
    Ok(flow)
}
fn drive(c: &Context, r: &Runner<'_>, cfg: &Config) -> Result<()> {
    let mut active: Vec<Live> = vec![];
    let wake = Notification::new().map_err(error)?;
    if let Some(op) = r.operation {
        let sender = wake.sender();
        op.on_cancel(move || sender.wake());
    }
    let mut watcher =
        DirWatcher::database_dirs(&[c.path.parent().unwrap(), &c.project.root]).map_err(error)?;
    let watch = c.args["watch"] == true;
    let mut started = false;
    let mut flow = current(c)?;
    let mut load_error = None;
    loop {
        wake.drain();
        if watcher.drain() {
            let was_invalid = load_error.is_some();
            match current(c) {
                Ok(new) => {
                    flow = new;
                    load_error = None;
                }
                Err(e) => load_error = Some(e),
            }
            if load_error.is_some() != was_invalid {
                let j = open(c.path, false)?;
                if let Some(e) = &load_error {
                    j.db.execute(
                        "INSERT OR REPLACE INTO todo_errors VALUES(?,?)",
                        params![c.owner, e.body["error"]["message"].as_str()],
                    )
                    .map_err(failure)?;
                } else {
                    j.db.execute("DELETE FROM todo_errors WHERE owner=?", [&c.owner])
                        .map_err(failure)?;
                }
            }
        }
        let stopping =
            c.stopped(&open(c.path, false)?)? || r.operation.is_some_and(|op| op.cancelled());
        for i in (0..active.len()).rev() {
            let live = &mut active[i];
            let stop =
                stopping || !open(c.path, false)?.eligible(live.claim.id, live.claim.revision)?;
            let result = if stop {
                Ok(String::new())
            } else {
                match live.read(c, &wake) {
                    Ok(None) => continue,
                    Ok(Some(s)) => Ok(s),
                    Err(e) => Err(e),
                }
            };
            if live.settle(c, &wake, result, stop)? {
                active.swap_remove(i);
            }
        }
        if stopping {
            break;
        }
        let mut deadline = active.iter().map(Live::deadline).min();
        if active.is_empty() && !watch {
            if let Some(e) = load_error.take() {
                return Err(e);
            }
        }
        if load_error.is_none() && active.len() < flow.limits.max_concurrent_agents as usize {
            let j = open(c.path, false)?;
            if c.stopped(&j)? {
                continue;
            }
            match j.choose(c.args)? {
                Choice::Start(id, role, n) => {
                    let claim = match j.transaction(|| j.claim(id, role, n, c, &flow, r)) {
                        Ok(claim) => claim,
                        Err(e) if e.body["error"]["code"] == "invalid_issue" => {
                            let message = e.body["error"]["message"].as_str();
                            let previous: Option<String> =
                                j.db.query_row(
                                    "SELECT message FROM todo_errors WHERE owner=?",
                                    [&c.owner],
                                    |r| r.get(0),
                                )
                                .optional()
                                .map_err(failure)?;
                            if previous.as_deref() != message {
                                j.db.execute(
                                    "INSERT OR REPLACE INTO todo_errors VALUES(?,?)",
                                    params![c.owner, message],
                                )
                                .map_err(failure)?;
                            }
                            drop(j);
                            if active.is_empty() && !watch {
                                return Err(e);
                            }
                            wake.wait_with(Some(&watcher), deadline).map_err(error)?;
                            continue;
                        }
                        Err(e) => return Err(e),
                    };
                    j.db.execute("DELETE FROM todo_errors WHERE owner=?", [&c.owner])
                        .map_err(failure)?;
                    drop(j);
                    let now = Instant::now();
                    let mut live = Live {
                        jobs: hooks::Jobs::new(&flow.hooks),
                        claim,
                        host: Host::open(cfg.clone()).map_err(error)?,
                        execution: Value::Null,
                        reader: None,
                        started: now,
                        progress: now,
                        turn: 0,
                        limits: flow.limits.clone(),
                    };
                    started = true;
                    match live.begin(c, &wake) {
                        Ok(()) => active.push(live),
                        Err(e) => {
                            let stopped = live.check(c).is_err();
                            live.settle(c, &wake, Err(e), stopped)?;
                        }
                    }
                    continue;
                }
                Choice::Wait(ms) => {
                    let due = Instant::now()
                        + Duration::from_millis((ms - now()).clamp(0, 86400000) as u64);
                    deadline = Some(deadline.map_or(due, |d| d.min(due)))
                }
                Choice::Empty if active.is_empty() && !watch => {
                    if !started && c.args.get("id").is_some() {
                        return Err(invalid(
                            "No eligible work. Check approval, dependencies and previous attempts.",
                        ));
                    }
                    break;
                }
                Choice::Empty => {}
            }
        }
        wake.wait_with(Some(&watcher), deadline).map_err(error)?;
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
    let has = |key: &str| args.get(key).is_some();
    if has("id") == (args["all"] == true)
        || has("harness") == has("command")
        || (has("reviewer") && has("review_command"))
    {
        return Err(invalid(
            "Select id or all, one ACP harness or command, and at most one reviewer.",
        ));
    }
    if !r.config.allows("acp") || !r.config.control {
        return Err(error("ACP control is required."));
    }
    let cfg = r.config;
    if !cfg.allows("stop") || (args["hooks"] == true && !cfg.allows("run")) {
        return Err(error(
            "This host requires local process control for supervision.",
        ));
    }
    let c = Context {
        path,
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
    let outcome = recover(&c, cfg).and_then(|_| drive(&c, r, cfg));
    let j = open(path, false)?;
    j.db.execute(
        "UPDATE todo_control SET owner=NULL WHERE owner=?",
        [&c.owner],
    )
    .map_err(failure)?;
    outcome?;
    j.db.query_row("SELECT count(*),coalesce(sum(status='handoff'),0),coalesce(sum(status='failed'),0),coalesce(sum(status='stopped'),0) FROM todo_runs WHERE owner=?",[&c.owner],|row|Ok(json!({
 "supervisor":c.owner,"attempts":row.get::<_,i64>(0)?,"handoff":row.get::<_,i64>(1)?,
 "failed":row.get::<_,i64>(2)?,"stopped":row.get::<_,i64>(3)?
 }))).map_err(failure)
}
