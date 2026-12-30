//! Ticket attempts borrow a persistent native process; they never own its lifetime.
#[path = "dispatch_lease.rs"]
mod dispatch_lease;
use super::drive::Control;
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Receiver,
    Arc,
};

fn target(plan: &Value) -> Result<(String, Option<String>)> {
    let raw = plan["existing_agent"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| invalid("Interactive workers require existing_agent."))?;
    let (name, suffix) = raw
        .rsplit_once('@')
        .map_or((raw, None), |(n, h)| (n, Some(h)));
    let host = suffix.or_else(|| plan["host"].as_str()).map(str::to_string);
    if name.is_empty() || host.as_deref().is_some_and(str::is_empty) {
        return Err(invalid("Use a native agent name or name@peer."));
    }
    Ok((name.into(), host))
}

fn discover(host: &mut Host, name: &str, machine: Option<&str>) -> Result<Value> {
    let args = machine.map_or(json!({}), |m| json!({"machine":m}));
    let found = call(host, "agent.list", args)?;
    let peers = found["peers"]
        .as_array()
        .ok_or_else(|| error("Agent discovery returned no peers."))?;
    let qualified = machine.map(|m| format!("{name}@{m}"));
    let peer = peers
        .iter()
        .find(|p| {
            p["status"] == "running"
                && p["messaging"] == true
                && ["id", "name", "address"].iter().any(|k| {
                    p[*k]
                        .as_str()
                        .is_some_and(|s| s == name || qualified.as_deref() == Some(s))
                })
        })
        .ok_or_else(|| {
            error(format!(
                "Existing agent '{name}' is not a running message recipient."
            ))
        })?;
    let mut args = json!({"target":peer["id"].as_str().unwrap_or(name)});
    if let Some(machine) = machine {
        args["machine"] = json!(machine);
    }
    let observed = call(host, "process.observe", args)?;
    if observed["state"] != "running" || observed["execution"].is_null() {
        return Err(error("Existing agent no longer has a live execution."));
    }
    Ok(observed)
}

pub(super) fn phase(j: &Journal, claim: &Claim, initial: &str) -> Result<Option<String>> {
    let issue = j.summary(claim.id)?;
    let state = issue["state"].as_str().unwrap_or("");
    let (name, machine) = target(&claim.plan)?;
    let expected = machine.map_or(name.clone(), |m| format!("{name}@{m}"));
    if issue["assignee"].as_str() != Some(expected.as_str()) {
        return Ok(Some(
            "Ticket reassigned; released persistent agent attempt.".into(),
        ));
    }
    if issue["revision"].as_i64() != Some(claim.revision) || state != initial {
        return Ok(Some(format!(
            "Ticket transitioned from {initial} to {state}."
        )));
    }
    Ok(None)
}

/// Journal watch is armed before dispatch and every state check; process exit
/// uses the manager's execution-scoped wait. Closing this host cancels only waits.
#[allow(clippy::too_many_arguments)]
pub(super) fn work(
    c: &Context,
    cfg: &Config,
    claim: Claim,
    mut flow: Arc<workflow::Flow>,
    wake: Notification,
    control: Receiver<Control>,
    cancelled: Arc<AtomicBool>,
) -> Result<Exit> {
    let mut host = Host::open(cfg.clone()).map_err(error)?;
    // Retain ownership until accounting closes, including on delivery failure.
    let mut lease = None;
    let result = run(
        c, &mut host, &claim, &mut flow, &wake, &control, &cancelled, &mut lease,
    );
    host.close();
    // Even a failed delivery closes its attempt, without ending the agent pane.
    let j = open(c.path, false)?;
    j.transaction(|| {
        super::super::binding::finish(&j, claim.run, super::super::binding::now_ns())
    })?;
    result
}

#[allow(clippy::too_many_arguments)]
fn run(
    c: &Context,
    host: &mut Host,
    claim: &Claim,
    flow: &mut Arc<workflow::Flow>,
    wake: &Notification,
    control: &Receiver<Control>,
    cancelled: &AtomicBool,
    lease: &mut Option<dispatch_lease::Lease>,
) -> Result<Exit> {
    let mut watcher = DirWatcher::database_dirs(&[c.path.parent().unwrap()]).map_err(error)?;
    let (name, machine) = target(&claim.plan)?;
    let observed = discover(host, &name, machine.as_deref())?;
    let execution = serde_json::from_value(observed["execution"].clone()).map_err(error)?;
    *lease = Some(dispatch_lease::acquire(&host.config.store_dir, &execution)?);
    let proc_id = observed["id"]
        .as_str()
        .ok_or_else(|| error("Agent has no process identity."))?;
    if machine.is_none() && claim.plan["workspace"].is_null() {
        if flow.workspace.strategy != workspace::Strategy::GitWorktree {
            return Err(invalid(
                "Interactive dispatch needs an existing workspace or git-worktree provisioning.",
            ));
        }
        workspace::prepare_for_flow(
            c.project,
            &claim.workspace,
            c.path,
            claim.id,
            claim.revision,
            flow,
        )?;
    } else if machine.is_some() && claim.plan["workspace"].is_null() {
        return Err(invalid(
            "Remote interactive workers require an explicit workspace.",
        ));
    }
    let prompt = native_runner::compose_role_prompt(
        &claim.role,
        claim.id,
        claim.plan["review_target"].as_str(),
        flow.render_issue(claim.issue.clone(), claim.attempt)?["prompt"]
            .as_str()
            .unwrap_or(""),
    );
    let mut binding = json!({"id":claim.id,"run":claim.run,"proc_id":proc_id,
        "workspace":claim.workspace,"persona":name,"provider":claim.plan["provider"],
        "model":claim.plan["target_model"],"reasoning_effort":claim.plan["reasoning_effort"],
        "start_ns":super::super::binding::now_ns(),"host":machine,"persistent":true});
    if !claim.plan["persona_id"].is_null() {
        binding["persona"] = claim.plan["persona_id"].clone();
    }
    binding::prepare_measurements(c.path, &mut binding)?;
    let initial = {
        let j = open(c.path, false)?;
        j.transaction(|| {
            if cancelled.load(Ordering::Acquire) || c.stopped(&j)? || !j.eligible(claim.id, &flow.tracker)? {
                return Err(error("Ticket is no longer eligible for interactive dispatch."));
            }
            super::super::binding::bind(&j, Some(&host.config.store_dir), &binding)?;
            j.db.execute("UPDATE todo_runs SET execution=?1 WHERE run=?2", params![observed["execution"].to_string(),claim.run]).map_err(failure)?;
            j.run_event(claim.run, c.actor, "todo.execution", json!({"status":"started"}));
            j.run_prompt(claim.run, &prompt)?;
            j.write_ticket(false, &json!({"id":claim.id,"action":"assign","note":machine.as_ref().map_or(name.clone(), |m| format!("{name}@{m}"))}), c.actor, false)?;
            let state = j.summary(claim.id)?["state"].as_str().unwrap_or("").to_string();
            if state.eq_ignore_ascii_case("todo") || state.eq_ignore_ascii_case("rework") {
                j.write_ticket(false, &json!({"id":claim.id,"action":"state","state":"In Progress"}), c.actor, false)?;
            }
            Ok(j.summary(claim.id)?["state"].as_str().unwrap_or("").to_string())
        })?
    };
    // Subscribe to process exit before message delivery, so fast exits cannot be missed.
    let mut wait_args = json!({"target":observed["execution"],"when":{"exit":true,"timeout_ms":flow.limits.turn_timeout_ms}});
    if let Some(m) = &machine {
        wait_args["machine"] = json!(m);
    }
    let wait = call(host, "wait", wait_args)?;
    let pending = host
        .prepare_read("operation.read", json!({"id":wait["id"]}))
        .map_err(error)?;
    let mut reader = pending.listen(wake.sender()).map_err(error)?;
    let recipient = machine
        .as_ref()
        .map_or(name.clone(), |m| format!("{name}@{m}"));
    let message = format!("[Todo attempt {} / ticket #{}]\nWorkspace: {}\n{}\nReport usage with todo bind-run --run {}. Move the ticket to Supervisor Review when ready; keep this agent running for subsequent assignments.",
        claim.run, claim.id, claim.workspace.display(), prompt, claim.run);
    {
        let j = open(c.path, false)?;
        if let Some(message) = phase(&j, claim, &initial)? {
            return Ok(Exit::Finished(message));
        }
        if cancelled.load(Ordering::Acquire)
            || c.stopped(&j)?
            || !j.eligible(claim.id, &flow.tracker)?
        {
            return Ok(Exit::Cancelled);
        }
    }
    call(
        host,
        "message.send",
        json!({"target":recipient,"text":message}),
    )?;
    let deadline = Instant::now() + Duration::from_millis(flow.limits.turn_timeout_ms as u64);
    loop {
        wake.drain();
        watcher.drain();
        let mut stop = false;
        for update in control.try_iter() {
            match update {
                Control::Reload(new) => *flow = new,
                Control::Stop => stop = true,
                Control::Stalled => return Err(error("Interactive attempt deadline exceeded.")),
            }
        }
        let j = open(c.path, false)?;
        if let Some(message) = phase(&j, claim, &initial)? {
            return Ok(Exit::Finished(message));
        }
        if stop
            || cancelled.load(Ordering::Acquire)
            || c.stopped(&j)?
            || !j.eligible(claim.id, &flow.tracker)?
        {
            return Ok(Exit::Cancelled);
        }
        drop(j);
        while let Some(event) = reader.try_read().map_err(error)? {
            if event.body["status"] != "ok" {
                return Err(event);
            }
            if reader.is_finished() {
                return Err(error("Persistent agent exited before ticket handoff."));
            }
        }
        if Instant::now() >= deadline {
            return Err(error("Interactive attempt deadline exceeded."));
        }
        wake.wait_with(Some(&watcher), Some(deadline))
            .map_err(error)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_agent_address_keeps_peer_identity() {
        assert_eq!(
            target(&json!({"existing_agent":"amber@linux"})).unwrap(),
            ("amber".into(), Some("linux".into()))
        );
        assert_eq!(
            target(&json!({"existing_agent":"amber","host":"linux"})).unwrap(),
            ("amber".into(), Some("linux".into()))
        );
        assert!(target(&json!({"existing_agent":""})).is_err());
    }
}
