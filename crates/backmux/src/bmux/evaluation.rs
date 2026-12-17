//! Disposable registry evaluation. The Linux network namespace sees only the
//! session's Unix socket. No native credentials or project directories are mounted.
use super::{
    gateway::{harness, Budget, Gateway, Route},
    providers::{self, Result},
};
mod client;
use crate::acp::{probe::CancelPipe, registry::*};
use client::Client;
use serde_json::{json, Value};
use std::{path::Path, sync::Arc};

pub fn entries() -> Result<Vec<AgentEntry>> {
    let home = resolve_home_dir()?;
    let reg = load_registry_cached_only(&home);
    Ok(detect_registry_agents(
        &reg,
        &std::env::var("PATH").unwrap_or_default(),
        &home,
        &Platform::current(),
    ))
}

fn conversation(
    probe: &mut Client,
    sid: &str,
    gateway: &Gateway,
    project: &Path,
    offline: bool,
    report: &mut Value,
) -> Result<()> {
    let seconds = if offline { 12 } else { 60 };
    let responses = || gateway.stats.lock().unwrap().responses;
    let before = responses();
    let result = probe.turn(
        sid,
        "Reply with exactly BM_OK. Remember the code fern42 for the next turn. Do not use tools.",
        seconds,
    )?;
    report["text"] = json!(result.contains("BM_OK") && responses() > before);
    report["chunks"] = json!(probe.chunks);
    if responses() == before {
        return Err("No inference reached the gateway.".into());
    }
    if !offline {
        let result = probe.turn(
            sid,
            "Return only the code I asked you to remember.",
            seconds,
        )?;
        report["context"] = json!(result.contains("fern42"));
    }
    let before = responses();
    let result = probe.turn(sid,"BM_READ: Use your file reading tool to read fixture.txt in the working directory. Return only its contents.",seconds)?;
    report["multi_turn"] = json!(responses() > before);
    report["read"] =
        json!(result.contains("fixture_value_742") && gateway.stats.lock().unwrap().file_result);
    if offline || report["read"] == true {
        let edit = if offline {
            "BM_EDIT: Create check.txt containing only the word verified."
        } else {
            "Create check.txt in the working directory containing only the word verified. Use your file editing tools."
        };
        let file = project.join("check.txt");
        let absent = !file.exists();
        probe.turn(sid, edit, seconds)?;
        report["edit"] = json!(absent && verified(&file));
    }
    if probe.session.support.stdio && report["text"] == true {
        let before = probe.calls;
        let prompt = "Call the Backmux MCP tool backmux_catalog with group access. Return only the action name that reports session identity. Do not use the shell or files.";
        let text = if offline {
            format!("BM_MCP: {prompt}")
        } else {
            prompt.to_owned()
        };
        let reply = probe.turn(sid, &text, seconds)?;
        report["mcp"] =
            json!(gateway.stats.lock().unwrap().catalog_result && reply.contains("access.self"));
        report["catalog_reply"] = json!(reply.contains("access.self"));
        report["catalog_tool_events"] = json!(probe.calls - before);
    }
    if offline {
        let (arrived, release) = gateway.hold_cancel()?;
        let stopped = probe
            .session
            .prompt(sid, "BM_CANCEL", 8, Some(&arrived), |_| {});
        drop(release);
        report["cancel_in_flight"] = json!(arrived.is_cancelled());
        report["cancel"] = json!(
            arrived.is_cancelled()
                && stopped
                    .as_ref()
                    .is_ok_and(|s| s["stopReason"] == "cancelled")
        );
        if let Err(e) = stopped {
            report["cancel_error"] = json!(e);
            if e.ends_with("timeout") {
                return Err(e);
            }
        }
        let failure = probe.turn(sid, "BM_FAIL", 8);
        let failed = gateway.stats.lock().unwrap().fixture_errors > 0;
        report["provider_error"] = json!(failed);
        report["acp_error"] = json!(failure.is_err());
        let before = responses();
        let reply = probe.turn(sid, "BM_RECOVER", 8);
        report["recovery"] = json!(
            failed && responses() > before && reply.as_ref().is_ok_and(|s| s.contains("BM_OK"))
        );
        if let Err(e) = reply {
            report["recovery_error"] = json!(e);
        }
    }
    Ok(())
}

// The disposable harness controls directory entries under /project. A symlink,
// device or named pipe must never make the host read outside the fixture.
fn verified(path: &Path) -> bool {
    use std::{fs::File, io::Read, os::unix::fs::OpenOptionsExt};
    let Ok(file) = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    else {
        return false;
    };
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= 64) {
        return false;
    }
    let mut text = String::new();
    file.take(65).read_to_string(&mut text).is_ok() && text.trim() == "verified"
}

pub fn test(
    store: &Path,
    entry: &AgentEntry,
    route: Route,
    budget: Option<Budget>,
    cancel: Arc<CancelPipe>,
) -> Value {
    let id = &entry.agent.id;
    let run = format!("eval-{:016x}", rand::random::<u64>());
    let mut report = json!({"id":id,"version":entry.agent.version,"method":harness::method(id),"installed":entry.is_runnable(),"time":providers::now(),"gateway":2,"run":run,"route":route});
    let result = (|| -> Result<()> {
        if !entry.is_runnable() {
            return Err("Adapter unavailable.".into());
        }
        if !route.offline && route.budget.is_none() {
            return Err("Set a live test budget.".into());
        }
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = tmp.path();
        let project = root.join("project");
        providers::dir(&project)?;
        std::fs::write(project.join("fixture.txt"), "fixture_value_742\n")
            .map_err(|e| e.to_string())?;
        let gateway = Gateway::start_for_harness(
            store,
            &root.join("model"),
            &run,
            route.clone(),
            budget,
            true,
            id,
        )?;
        let mut probe = Client::start(entry, root, &gateway.token, &route.model, cancel.clone())?;
        report["launch"] = json!(true);
        let work = (|| -> Result<()> {
            probe.initialize(&mut report)?;
            let sid = probe.create(id, &mut report)?;
            let result = conversation(
                &mut probe,
                &sid,
                &gateway,
                &project,
                route.offline,
                &mut report,
            );
            report["tool_calls"] = json!(probe.calls);
            if !cancel.is_cancelled() {
                probe.discover(&sid, &mut report);
            }
            if result.is_ok() && !cancel.is_cancelled() {
                probe.restore(&sid, &mut report);
                if route.offline && probe.session.support.recovery_methods().next().is_some() {
                    drop(probe);
                    let mut fresh = json!({});
                    let restarted = Client::start(entry, root, &gateway.token, &route.model, cancel.clone())
                        .and_then(|mut new| {
                            new.session.initialize(20)?;
                            new.discover(&sid, &mut fresh);
                            new.restore(&sid, &mut fresh);
                            Ok(())
                        });
                    if let Err(e) = restarted {
                        fresh["error"] = json!(e);
                    }
                    report["fresh_home"] = fresh;
                }
            }
            result
        })();
        report["stats"] = json!(gateway.stats.lock().unwrap().clone());
        work
    })();
    if let Err(e) = result {
        report["error"] = json!(e)
    }
    if let Err(e) = providers::append(store, "compatibility.jsonl", &report) {
        report["storage_error"] = json!(e)
    }
    report
}
