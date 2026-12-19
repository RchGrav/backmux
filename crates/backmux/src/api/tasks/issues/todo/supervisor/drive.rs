use super::*;
fn current(c: &Context, cfg: &Config) -> Result<workflow::Flow> {
    let flow = workflow::load(&c.project.root, &c.cwd, c.args)?;
    if flow.hooks.configured() && !cfg.allows("run") {
        return Err(invalid("This host does not allow workflow jobs."));
    }
    flow.bindings(c.args)?;
    Ok(flow)
}
pub(super) fn drive(c: &Context, r: &Runner<'_>, cfg: &Config) -> Result<()> {
    let mut active: Vec<Live> = vec![];
    let wake = Notification::new().map_err(error)?;
    if let Some(op) = r.operation {
        let sender = wake.sender();
        op.on_cancel(move || sender.wake());
    }
    let mut flow = current(c, cfg)?;
    let mut watcher =
        DirWatcher::database_dirs(&[c.path.parent().unwrap(), &flow.watch_dir]).map_err(error)?;
    let watch = c.args["watch"]
        .as_bool()
        .unwrap_or(c.args.get("id").is_none() && c.args["all"] != true);
    let mut started = false;
    let mut tick = Instant::now() + Duration::from_millis(flow.interval_ms);
    let mut load_error = None;
    let mut sweep = true;
    loop {
        wake.drain();
        let reconcile = Instant::now() >= tick;
        if watcher.drain() || reconcile {
            let was_invalid = load_error.is_some();
            match current(c, cfg) {
                Ok(new) => {
                    flow = new;
                    load_error = None;
                }
                Err(e) => load_error = Some(e),
            }
            let next_tick = Instant::now() + Duration::from_millis(flow.interval_ms);
            tick = if reconcile {
                next_tick
            } else {
                tick.min(next_tick)
            };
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
        let stopping = match open(c.path, false).and_then(|j| c.stopped(&j)) {
            Ok(v) => v,
            Err(e) if !active.is_empty() => {
                eprintln!(
                    "backmux todo · refresh unavailable · {}",
                    e.body["error"]["message"]
                );
                wake.wait_with(Some(&watcher), Some(tick)).map_err(error)?;
                continue;
            }
            Err(e) => return Err(e),
        } || r.operation.is_some_and(|op| op.cancelled());
        for i in (0..active.len()).rev() {
            let live = &mut active[i];
            live.tracker = flow.tracker.clone();
            live.limits.max_retry_backoff_ms = flow.limits.max_retry_backoff_ms;
            let stop = !live.finalizing()
                && (stopping
                    || (reconcile
                        && match open(c.path, false)
                            .and_then(|j| j.eligible(live.claim.id, &flow.tracker))
                        {
                            Ok(v) => !v,
                            Err(e) => {
                                eprintln!("issue_id={} issue_identifier=BM-{} outcome=refresh_failed reason={}", live.claim.id, live.claim.id,e.body["error"]["message"]);
                                false
                            }
                        }));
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
                sweep = true;
                active.swap_remove(i);
            }
        }
        if load_error.is_none() && (sweep || reconcile || active.is_empty()) {
            sweep = false;
            if let Err(e) = cleanup::sweep(c, cfg, &flow) {
                eprintln!("backmux todo cleanup · {}", e.body["error"]["message"]);
            }
        }
        if stopping && active.is_empty() {
            break;
        }
        let mut deadline = active.iter().map(Live::deadline).chain([tick]).min();
        if active.is_empty() && !watch {
            if let Some(e) = load_error.take() {
                return Err(e);
            }
        }
        if load_error.is_none() && !stopping {
            let args = flow.bindings(c.args)?;
            let j = open(c.path, false)?;
            if c.stopped(&j)? {
                continue;
            }
            match j.choose(
                &args,
                &flow,
                active.len() < flow.limits.max_concurrent_agents as usize,
                &c.owner,
            )? {
                Choice::Start(id, n) => {
                    let claim = j.transaction(|| j.claim(id, n, c, &flow, &args, r))?;
                    drop(j);
                    let now = Instant::now();
                    let mut live = Live {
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
                    };
                    started = true;
                    match live.begin(c, &wake) {
                        Ok(()) => active.push(live),
                        Err(e) => {
                            let stopped = live.check(c).is_err();
                            if !live.settle(c, &wake, Err(e), stopped)? {
                                active.push(live);
                            }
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
                            "No eligible work. Check state, labels and dependencies.",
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
