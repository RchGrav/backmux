use super::*;
fn current(c: &Context) -> Result<workflow::Flow> {
    let flow = workflow::load(&c.project.root, &c.cwd, c.args)?;
    if flow.hooks.configured() && c.args["hooks"] != true {
        return Err(invalid(
            "Review the workflow shell hooks. Pass --hooks to authorize them.",
        ));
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
    let mut flow = current(c)?;
    let mut watcher =
        DirWatcher::database_dirs(&[c.path.parent().unwrap(), &flow.watch_dir]).map_err(error)?;
    let watch = c.args["watch"] == true;
    let mut started = false;
    let mut tick = Instant::now() + Duration::from_millis(flow.interval_ms);
    let mut load_error = None;
    loop {
        wake.drain();
        if watcher.drain() || Instant::now() >= tick {
            let was_invalid = load_error.is_some();
            match current(c) {
                Ok(new) => {
                    flow = new;
                    load_error = None;
                }
                Err(e) => load_error = Some(e),
            }
            tick = Instant::now() + Duration::from_millis(flow.interval_ms);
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
            let stop = !live.finalizing()
                && (stopping || {
                    let j = open(c.path, false)?;
                    !j.eligible(live.claim.id, live.claim.revision)?
                        || !flow.tracker.routes(&j, live.claim.id, "in-progress")?
                });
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
        if active.is_empty() && load_error.is_none() {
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
            )? {
                Choice::Start(id, role, n) => {
                    let claim = j.transaction(|| j.claim(id, role, n, c, &flow, &args, r))?;
                    drop(j);
                    let now = Instant::now();
                    let mut live = Live {
                        prepared: false,
                        review: args.get("reviewer").is_some()
                            || args.get("review_command").is_some(),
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
