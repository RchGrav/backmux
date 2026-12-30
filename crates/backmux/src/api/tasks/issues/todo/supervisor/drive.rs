//! The scheduler owns dispatch. A worker owns its checkout, hooks and ACP
//! connection. A blocked handshake cannot prevent reconciliation or another start.
mod schedule;
use super::*;
use schedule::Schedule;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};

fn current(c: &Context, cfg: &Config) -> Result<workflow::Flow> {
    let flow = workflow::load(&c.project.root, &c.cwd, c.args)?;
    if (flow.hooks.configured() || flow.uses_native_only()) && !cfg.allows("run") {
        return Err(invalid("This host does not allow workflow jobs."));
    }
    if flow.pool.is_empty() {
        flow.bindings(c.args)?;
    }
    Ok(flow)
}

pub(super) enum Control {
    Reload(Arc<workflow::Flow>),
    Stop,
    Stalled,
}

// A worker publishes only the latest ACP activity. Wake the supervisor on
// first activity. Further updates can only move the deadline later.
#[derive(Clone, Default)]
struct Activity(Arc<Mutex<Option<Instant>>>);
impl Activity {
    fn publish(&self, progress: Option<Instant>, wake: &crate::events::WakeSender) {
        let mut last = self.0.lock().unwrap();
        if *last == progress {
            return;
        }
        let arm = last.is_none();
        *last = progress;
        if arm {
            wake.wake()
        }
    }
    fn check(&self, ms: i64, now: Instant) -> std::result::Result<Option<Instant>, ()> {
        if ms <= 0 {
            return Ok(None);
        }
        let mut last = self.0.lock().unwrap();
        let deadline = last.map(|time| time + Duration::from_millis(ms as u64));
        if deadline.is_some_and(|time| time <= now) {
            *last = None;
            return Err(());
        }
        Ok(deadline)
    }
}
struct Worker {
    activity: Activity,
    id: i64,
    run: i64,
    state: String,
    attempt: i64,
    host: Option<String>,
    agent: String,
    cancel: Arc<AtomicBool>,
    send: mpsc::SyncSender<Control>,
    wake: crate::events::WakeSender,
}
impl Worker {
    fn signal(&self, update: Control) {
        if matches!(update, Control::Stop) {
            self.cancel.store(true, Ordering::Release);
        }
        let _ = self.send.try_send(update);
        self.wake.wake();
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.signal(Control::Stop);
    }
}

#[allow(clippy::too_many_arguments)]
fn work(
    c: &Context,
    cfg: &Config,
    claim: Claim,
    flow: Arc<workflow::Flow>,
    wake: Notification,
    control: mpsc::Receiver<Control>,
    activity: Activity,
    supervisor: &crate::events::WakeSender,
    cancelled: Arc<AtomicBool>,
) -> Result<Exit> {
    if claim.plan["runner"] == "interactive" {
        return interactive::work(c, cfg, claim, flow, wake, control, cancelled);
    }
    let now = Instant::now();
    let mut live = Live {
        remote: None,
        prepared: false,
        tracker: flow.tracker.clone(),
        blocked: false,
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
            match update {
                Control::Reload(flow) => {
                    live.tracker = flow.tracker.clone();
                    live.jobs.reload(&flow.hooks);
                    live.flow = flow;
                }
                Control::Stalled if !live.finalizing() => {
                    start = Some(error("ACP inactivity deadline exceeded."))
                }
                Control::Stalled => {}
                Control::Stop => cancel = true,
            }
        }
        cancel |= cancelled.load(Ordering::Acquire);
        let stop = cancel && !live.finalizing();
        let result = if stop {
            Some(Ok(String::new()))
        } else if let Some(e) = start.take() {
            Some(Err(e))
        } else {
            live.read(c, &wake).transpose()
        };
        if let Some(outcome) = result {
            if let Some(exit) = live.settle(c, &wake, outcome, stop)? {
                return Ok(exit);
            }
        }
        activity.publish(
            (live.remote.is_none() && !live.jobs.active() && live.claim.plan["runner"] != "native")
                .then_some(live.progress),
            supervisor,
        );
        wake.wait_until(live.deadline()).map_err(error)?;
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
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "backmux todo · {}",
        e.body["error"]["message"]
    );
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
    if let Some(wf) = flow.watch_file.as_deref() {
        watcher.sync_files(&[wf]);
    }
    save_config(c, &flow, None)?;
    if let Err(e) = cleanup::discover(c, &flow) {
        log(&e);
    }
    if let Err(e) = cleanup::sweep(c, cfg, &flow) {
        log(&e);
    }
    // Bound bursts of worker/cleanup completions; producers backpressure until drained.
    let (done, completed) = mpsc::sync_channel::<Option<(i64, Result<Exit>)>>(64);
    std::thread::scope(|scope| {
        // Own the receiver here so early errors disconnect blocked senders before joining.
        let completed = completed;
        let mut active: Vec<Worker> = Vec::new();
        let mut startup = true;
        let mut schedule = Schedule::default();
        let mut cleaning = false;
        let mut sweep = false;
        let mut invalid = false;
        let mut stopping = false;
        loop {
            wake.drain();
            let changed = watcher.drain() | std::mem::take(&mut startup);
            let mut dispatch_ready = changed;
            for event in completed.try_iter() {
                if let Some((run, result)) = event {
                    if let Some(index) = active.iter().position(|w| w.run == run) {
                        let worker = active.swap_remove(index);
                        schedule.finish(c, &flow.limits, worker, result)?;
                        dispatch_ready = true;
                        sweep = true;
                    }
                } else {
                    cleaning = false;
                }
            }
            if changed {
                if let Some(wf) = flow.watch_file.as_deref() {
                    watcher.sync_files(&[wf]);
                }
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
                            w.signal(Control::Reload(flow.clone()));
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
            let mut stall = None::<Instant>;
            for w in &mut active {
                if !stopping {
                    match w
                        .activity
                        .check(flow.limits.stall_timeout_ms, Instant::now())
                    {
                        Ok(Some(end)) => stall = Some(stall.map_or(end, |s| s.min(end))),
                        Err(()) => w.signal(Control::Stalled),
                        _ => {}
                    }
                }
                if stopping {
                    w.signal(Control::Stop);
                } else if changed {
                    match open(c.path, false).and_then(|j| j.route(w.id, &flow.tracker)) {
                        Ok(Some(state)) => w.state = state,
                        Ok(None) => w.signal(Control::Stop),
                        Err(e) => log_issue(c, w.id, w.run, w.host.as_deref(), "reconcile", &e),
                    }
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
            // Journal and workflow changes wake the supervisor. Only pending
            // retries, continuations and inactivity deadlines arm a timer.
            if !stopping {
                let candidates = schedule.candidates(c, &flow.tracker, dispatch_ready);
                for id in candidates {
                    if active.iter().any(|w| w.id == id) {
                        continue;
                    }
                    let (claim, state, host, worker_wake) =
                        match schedule.claim(c, &flow, &active, id) {
                            Ok(Some(start)) => start,
                            Ok(None) => continue,
                            Err(e) => {
                                schedule.failed(c, &flow.limits, id, &e);
                                continue;
                            }
                        };
                    // Bound reload bursts; cancellation also has an atomic flag so stop cannot be lost.
                    let (send, rx) = mpsc::sync_channel(16);
                    let run = claim.run;
                    let agent = claim.plan["agent_name"]
                        .as_str()
                        .or_else(|| claim.plan["harness"].as_str())
                        .unwrap_or("")
                        .to_string();
                    let activity = Activity::default();
                    let cancelled = Arc::new(AtomicBool::new(false));
                    active.push(Worker {
                        activity: activity.clone(),
                        id,
                        run,
                        state,
                        attempt: claim.attempt,
                        host,
                        agent,
                        cancel: cancelled.clone(),
                        send,
                        wake: worker_wake.sender(),
                    });
                    let (flow, tx, signal) = (flow.clone(), done.clone(), wake.sender());
                    scope.spawn(move || {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            work(
                                c,
                                cfg,
                                claim,
                                flow,
                                worker_wake,
                                rx,
                                activity,
                                &signal,
                                cancelled,
                            )
                        }))
                        .unwrap_or_else(|_| Err(error("Worker panicked.")));
                        let _ = tx.send(Some((run, result)));
                        signal.wake();
                    });
                }
            }
            let deadline = schedule
                .next()
                .into_iter()
                .chain(stall)
                .min()
                .filter(|_| !stopping);
            wake.wait_with(Some(&watcher), deadline).map_err(error)?;
        }
        Ok(())
    })
}
