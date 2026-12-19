//! The scheduler owns dispatch. A worker owns its checkout, hooks and ACP
//! connection. A blocked handshake cannot prevent reconciliation or another start.
use super::*;
use std::sync::{mpsc, Arc};

fn current(c: &Context, cfg: &Config) -> Result<workflow::Flow> {
    let flow = workflow::load(&c.project.root, &c.cwd, c.args)?;
    if flow.hooks.configured() && !cfg.allows("run") {
        return Err(invalid("This host does not allow workflow jobs."));
    }
    flow.bindings(c.args)?;
    Ok(flow)
}

struct Worker {
    id: i64,
    host: Option<String>,
    send: mpsc::Sender<Option<Arc<workflow::Flow>>>,
    wake: crate::events::WakeSender,
}
impl Worker {
    fn signal(&self, update: Option<Arc<workflow::Flow>>) {
        let _ = self.send.send(update);
        self.wake.wake();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.signal(None);
    }
}

fn work(
    c: &Context,
    cfg: &Config,
    claim: Claim,
    flow: Arc<workflow::Flow>,
    wake: Notification,
    control: mpsc::Receiver<Option<Arc<workflow::Flow>>>,
) -> Result<()> {
    let now = Instant::now();
    let mut live = Live {
        remote: None,
        prepared: false,
        tracker: flow.tracker.clone(),
        blocked: false,
        read_ms: flow.acp.read_timeout_ms.unwrap_or(5000),
        jobs: hooks::Jobs::new(&flow.hooks),
        claim,
        host: Host::open(cfg.clone()).map_err(error)?,
        execution: Value::Null,
        reader: None,
        started: now,
        progress: now,
        turn: 0,
        limits: flow.limits.clone(),
        flow,
    };
    let mut start = live.begin(c, &wake).err();
    let mut cancel = false;
    loop {
        wake.drain();
        for update in control.try_iter() {
            if let Some(flow) = update {
                live.tracker = flow.tracker.clone();
                live.jobs.reload(&flow.hooks);
                live.limits.max_retry_backoff_ms = flow.limits.max_retry_backoff_ms;
                live.flow = flow;
            } else {
                cancel = true;
            }
        }
        let stop = cancel && !live.finalizing();
        let result = if stop {
            Some(Ok(String::new()))
        } else if let Some(e) = start.take() {
            Some(Err(e))
        } else {
            live.read(c, &wake).transpose()
        };
        if let Some(outcome) = result {
            if live.settle(c, &wake, outcome, stop)? {
                return Ok(());
            }
        }
        wake.wait_until(Some(live.deadline())).map_err(error)?;
    }
}

fn save_config(c: &Context, flow: &workflow::Flow, problem: Option<&Reply>) -> Result<()> {
    let j = open(c.path, false)?;
    j.transaction(|| {
        if let Some(e) = problem {
            j.db.execute(
                "INSERT OR REPLACE INTO todo_errors VALUES(?,?)",
                params![c.owner, e.body["error"]["message"].as_str()],
            )
            .map_err(failure)?;
        } else {
            j.db.execute("DELETE FROM todo_errors WHERE owner=?", [&c.owner])
                .map_err(failure)?;
            j.db.execute(
                "INSERT OR REPLACE INTO todo_settings VALUES(1,?,?)",
                params![c.owner, json!(flow.tracker).to_string()],
            )
            .map_err(failure)?;
        }
        Ok(())
    })
}
fn log(e: &Reply) {
    eprintln!("backmux todo · {}", e.body["error"]["message"]);
}
pub(super) fn drive(c: &Context, r: &Runner<'_>, cfg: &Config) -> Result<()> {
    let wake = Notification::new().map_err(error)?;
    if let Some(op) = r.operation {
        let sender = wake.sender();
        op.on_cancel(move || sender.wake());
    }
    let mut flow = Arc::new(current(c, cfg)?);
    let mut watcher =
        DirWatcher::database_dirs(&[c.path.parent().unwrap(), &flow.watch_dir]).map_err(error)?;
    save_config(c, &flow, None)?;
    if let Err(e) = cleanup::sweep(c, cfg, &flow) {
        log(&e);
    }
    let (done, completed) = mpsc::channel();
    std::thread::scope(|scope| {
        let mut active: Vec<Worker> = Vec::new();
        let mut startup = true;
        let mut next_retry = None;
        let mut refresh_failures: i64 = 0;
        let mut cleaning = false;
        let mut sweep = false;
        let mut invalid = false;
        let mut stopping = false;
        loop {
            wake.drain();
            let changed = watcher.drain() | std::mem::take(&mut startup);
            let mut dispatch_ready = changed || refresh_failures > 0;
            let mut check_retry = next_retry.is_some_and(|ms| ms <= now());
            for id in completed.try_iter() {
                if let Some(id) = id {
                    active.retain(|w| w.id != id);
                    check_retry = true;
                    dispatch_ready = true;
                    sweep = true;
                } else {
                    cleaning = false;
                }
            }
            if changed {
                match current(c, cfg) {
                    Ok(new) => {
                        let changed = invalid || json!(flow.tracker) != json!(new.tracker);
                        flow = Arc::new(new);
                        if changed {
                            if let Err(e) = save_config(c, &flow, None) {
                                log(&e);
                            }
                        }
                        invalid = false;
                        for w in &active {
                            w.signal(Some(flow.clone()));
                        }
                    }
                    Err(e) if !invalid => {
                        log(&e);
                        invalid = true;
                        if let Err(e) = save_config(c, &flow, Some(&e)) {
                            log(&e);
                        }
                    }
                    Err(_) => {}
                }
            }
            if changed {
                sweep = true;
            }
            stopping |= r.operation.is_some_and(|op| op.cancelled());
            match open(c.path, false).and_then(|j| c.stopped(&j)) {
                Ok(stop) => stopping |= stop,
                Err(e) => log(&e),
            }
            for w in &active {
                if stopping
                    || changed
                        && match open(c.path, false)
                            .and_then(|j| j.keep_running(w.id, &flow.tracker))
                        {
                            Ok(eligible) => !eligible,
                            Err(e) => {
                                log(&e);
                                false
                            }
                        }
                {
                    w.signal(None);
                }
            }
            if sweep && !cleaning {
                cleaning = true;
                sweep = false;
                let (flow, tx, signal) = (flow.clone(), done.clone(), wake.sender());
                scope.spawn(move || {
                    if let Err(e) = cleanup::sweep(c, cfg, &flow) {
                        log(&e);
                    }
                    let _ = tx.send(None);
                    signal.wake();
                });
            }
            if stopping && active.is_empty() && !cleaning {
                break;
            }
            // Local SQLite and workflow changes wake the supervisor. The only
            // timed wakeup is a pending Symphony retry or continuation.
            if !stopping && (dispatch_ready || check_retry) {
                let mut dispatch = || -> Result<Option<i64>> {
                    let mut args = flow.bindings(c.args)?;
                    loop {
                        let j = open(c.path, false)?;
                        if c.stopped(&j)? {
                            return Ok(None);
                        }
                        let pool = &flow.worker;
                        let mut available = pool
                            .ssh_hosts
                            .iter()
                            .map(|h| {
                                (
                                    h,
                                    active.iter().filter(|w| w.host.as_ref() == Some(h)).count(),
                                )
                            })
                            .filter(|(_, n)| {
                                pool.max_concurrent_agents_per_host
                                    .is_none_or(|cap| *n < cap)
                            })
                            .collect::<Vec<_>>();
                        available.sort_by_key(|(_, n)| *n);
                        let room = active.len() < flow.limits.max_concurrent_agents as usize
                            && (pool.ssh_hosts.is_empty() || !available.is_empty());
                        let (id, n) = match j.choose(dispatch_ready, &flow, room, &c.owner)? {
                            Choice::Start(id, n) => (id, n),
                            Choice::Wait(ms) => return Ok(Some(ms)),
                            Choice::Empty => return Ok(None),
                        };
                        let previous:Option<String>=j.db.query_row("SELECT host FROM todo_hosts JOIN todo_runs USING(run) WHERE issue=? ORDER BY run DESC LIMIT 1",[id],|r|r.get(0)).optional().map_err(failure)?;
                        let host = available
                            .iter()
                            .find(|(h, _)| Some(*h) == previous.as_ref())
                            .or_else(|| available.first())
                            .map(|(h, _)| (*h).clone());
                        args["host"] = json!(host);
                        let worker_wake = Notification::new().map_err(error)?;
                        let (send, rx) = mpsc::channel();
                        let claim = j.transaction(|| j.claim(id, n, c, &flow, &args))?;
                        drop(j);
                        active.push(Worker {
                            id,
                            host,
                            send,
                            wake: worker_wake.sender(),
                        });
                        let (flow, tx, signal) = (flow.clone(), done.clone(), wake.sender());
                        scope.spawn(move || {
                            let run = claim.run;
                            let delay = flow.limits.backoff(n + 1);
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    work(c, cfg, claim, flow, worker_wake, rx)
                                }))
                                .unwrap_or_else(|_| Err(error("Worker panicked.")));
                            if let Err(e) = result {
                                log(&e);
                                let reason = e.body["error"]["message"]
                                    .as_str()
                                    .unwrap_or("Worker failed.");
                                if let Err(e) = c.update(run, "retry", reason, Some(now() + delay))
                                {
                                    log(&e);
                                }
                            }
                            let _ = tx.send(Some(id));
                            signal.wake();
                        });
                    }
                };
                match dispatch() {
                    Ok(next) => {
                        refresh_failures = 0;
                        next_retry = next;
                    }
                    Err(e) => {
                        // A failed tracker read must not strand an outstanding
                        // retry. Recover that dispatch, including fresh claims.
                        log(&e);
                        refresh_failures = refresh_failures.saturating_add(1);
                        let recovery = now() + flow.limits.backoff(refresh_failures);
                        next_retry = Some(
                            next_retry
                                .filter(|&ms| ms > now())
                                .map_or(recovery, |ms| ms.min(recovery)),
                        );
                    }
                }
            }
            let deadline = next_retry
                .filter(|_| !stopping)
                .map(|ms| Instant::now() + Duration::from_millis((ms - now()).max(0) as u64));
            wake.wait_with(Some(&watcher), deadline).map_err(error)?;
        }
        Ok(())
    })
}
