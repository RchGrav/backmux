//! The web console runs as a retained, exit-tracked Backmux service. Listener
//! status is an application readiness signal, never authority to signal a PID.
use super::{
    listeners,
    server::{parse_args, ServerConfig},
    state::{published_status, read_live_status, WebConfigFile, WebStatusFile},
};
use crate::{
    api::{
        launch::{LaunchMode, LaunchPlan, Termination, TerminationTarget},
        Config, ExecutionRef, Host, LaunchSetting, ProcessObservation, ProcessState, RecordEdit,
        Reply,
    },
    events::{DirWatcher, Notification},
};
use serde_json::{json, Value};
use std::{
    env, fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const NAME: &str = "backmux-web";

fn is_managed_web_argv(argv: Option<&Vec<Value>>) -> bool {
    matches!(
        argv.map(Vec::as_slice),
        Some([program, command, flag])
            if program.as_str().is_some_and(|s| !s.is_empty())
                && command == "web"
                && flag == "--managed"
    )
}

fn refresh_log_symlink(web: &Path, id: &str) {
    let link = web.join("server.log");
    let target = PathBuf::from(format!("../{id}.log"));
    // Keep the historical log path for fresh installs and never replace a
    // previous release's regular log file, but refresh a stale symlink if
    // backmux-web was renamed and recreated with a new process ID.
    if fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink())
        && fs::read_link(&link).ok().as_deref() != Some(target.as_path())
    {
        let _ = fs::remove_file(&link);
    }
    let _ = symlink(&target, &link);
}

fn canonical_store(store: &Path) -> PathBuf {
    if let Ok(p) = fs::canonicalize(store) {
        return p;
    }
    let mut tail = Vec::new();
    let mut cur = store;
    while let Some(name) = cur.file_name() {
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else { break };
        if let Ok(mut base) = fs::canonicalize(parent) {
            for part in tail.into_iter().rev() {
                base.push(part);
            }
            return base;
        }
        cur = parent;
    }
    store.into()
}

fn host(store: &Path) -> Result<Host, String> {
    Host::open(Config {
        store_dir: canonical_store(store),
        verbs: ["manager", "run", "server", "set", "start", "stop"]
            .map(String::from)
            .into(),
        ..Default::default()
    })
    .map_err(|e| e.to_string())
}

fn diagnostic(reply: Reply) -> String {
    reply.body["error"]["message"]
        .as_str()
        .unwrap_or("The process manager could not complete the web service operation.")
        .trim()
        .into()
}

fn observe(host: &mut Host, target: &str) -> Result<Option<ProcessObservation>, String> {
    match host.observe_process(target) {
        Ok(record) => Ok(Some(record)),
        Err(reply) if reply.body["error"]["code"] == "not_found" => Ok(None),
        Err(reply) => Err(diagnostic(reply)),
    }
}

pub(super) fn is_current(store: &Path, status: &WebStatusFile) -> Result<bool, String> {
    let Some(execution) = &status.execution else {
        return Ok(false);
    };
    Ok(
        observe(&mut host(store)?, execution.process.id())?.is_some_and(|r| {
            r.state == ProcessState::Running
                && r.kind == "Service"
                && r.records_exit
                && r.execution.as_ref() == Some(execution)
                && r.pid == status.pid.map(|pid| pid as i32)
        }),
    )
}

/// A retained launch reads the same saved settings as the Server panel, even
/// when started from the process manager. A shell's inherited ID cannot opt in.
pub(super) fn configuration(
    store: &Path,
    args: &[String],
) -> Result<(ServerConfig, Option<WebConfigFile>), String> {
    if args != ["--managed"] {
        return parse_args(args).map(|server| (server, None));
    }
    let id = env::var("BACKMUX_ID").map_err(|_| "Start the service with backmux web start.")?;
    // The launcher confirms exec before publishing the process record. On
    // restart the previous execution may still be visible until that write.
    let mut host = host(store)?;
    let mut watcher = DirWatcher::new();
    if watcher.sync_dirs(&[store.into()].into()).is_empty() {
        return Err("Cannot watch the web service record.".into());
    }
    let ready = Notification::new().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let record = loop {
        watcher.drain();
        if let Some(record) = observe(&mut host, &id)?
            .filter(|r| r.kind == "Service" && r.pid == Some(std::process::id() as i32))
        {
            break record;
        }
        if Instant::now() >= deadline {
            return Err("Cannot identify this web service in the process manager.".into());
        }
        ready
            .wait_with(Some(&watcher), Some(deadline))
            .map_err(|e| e.to_string())?;
    };
    let cfg = WebConfigFile::load(store);
    listeners::check(store, &cfg, &WebStatusFile::default())?;
    let mut server = parse_args(&cfg.to_cli_args(None))?;
    if let Some(desktop) = super::windows::reconcile(store, &cfg)? {
        server.lan_desktop = Some(desktop);
    }
    server.execution = Some(record.execution.ok_or("Missing web execution identity.")?);
    Ok((server, Some(cfg)))
}

fn launch(host: &mut Host, project: Option<&Path>) -> Result<ExecutionRef, String> {
    let exe = fs::canonicalize(crate::executable::resolve_installed_self_exe()?)
        .map_err(|e| format!("Cannot resolve the Backmux executable. {e}"))?;
    let exe = exe.to_str().ok_or("Invalid Backmux executable path.")?;
    let argv = vec![exe.to_owned(), "web".into(), "--managed".into()];
    let cwd = project
        .map(|p| p.to_str().ok_or("Invalid web project path."))
        .transpose()?;
    if let Some(record) = observe(host, NAME)? {
        let target = record.id.id();
        let info = host
            .call("process.inspect", json!({"target":target}), None)
            .map_err(|e| e.to_string())?;
        let saved_argv = info.body["data"]["record"]["argv"].as_array();
        if record.kind != "Service" || !record.records_exit || !is_managed_web_argv(saved_argv) {
            return Err(format!(
                "Another program uses the name {NAME}. Rename it before starting Web."
            ));
        }
        if record.state == ProcessState::Running {
            return record
                .execution
                .ok_or_else(|| "Missing web execution identity.".into());
        }
        if saved_argv.and_then(|v| v.first()).and_then(Value::as_str) != Some(exe) {
            host.edit_process(
                RecordEdit::Setting(LaunchSetting::Set {
                    key: "program",
                    value: exe,
                }),
                target,
            )
            .map_err(diagnostic)?;
        }
        if let Some(path) = cwd {
            host.edit_process(
                RecordEdit::Setting(LaunchSetting::Set {
                    key: "working",
                    value: path,
                }),
                target,
            )
            .map_err(diagnostic)?;
        }
        return host
            .start(target)
            .map_err(diagnostic)?
            .execution
            .ok_or_else(|| "Missing web execution identity.".into());
    }
    let mut plan = LaunchPlan::new(LaunchMode::Service, argv);
    plan.name = Some(NAME.into());
    plan.cwd = cwd.map(String::from);
    plan.track_exit = true;
    Ok(host.launch(plan).map_err(diagnostic)?.execution)
}

fn failure(host: &mut Host, execution: &ExecutionRef) -> String {
    let id = execution.process.id();
    let hint = format!("Run backmux logs {id} for details.");
    let Ok(log) = host.read_execution_logs(execution) else {
        return format!("Web server exited during startup. {hint}");
    };
    let line = log
        .stderr
        .lines()
        .chain(log.stdout.lines())
        .rev()
        .find_map(|s| s.strip_prefix("backmux: "))
        .unwrap_or("Web server exited during startup.");
    format!("{line} {hint}")
}

fn saved_managed_program(store: &Path, status: &WebStatusFile) -> Option<String> {
    let execution = status.execution.as_ref()?;
    let mut h = host(store).ok()?;
    let info = h
        .call(
            "process.inspect",
            json!({"target": execution.process.id()}),
            None,
        )
        .ok()?;
    info.body["data"]["record"]["argv"]
        .as_array()
        .and_then(|v| v.first())
        .and_then(Value::as_str)
        .map(String::from)
}

pub fn start_service(
    store: &Path,
    project: Option<&Path>,
    cfg_override: Option<WebConfigFile>,
) -> Result<WebStatusFile, String> {
    let web = store.join("web");
    fs::create_dir_all(&web).map_err(|e| format!("Cannot create {}: {e}", web.display()))?;
    fs::set_permissions(&web, fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    // Listener publication and tracked exit are atomic writes in separate
    // directories. Arm both before inspecting status or launching anything.
    let mut watcher = DirWatcher::new();
    if watcher.sync_dirs(&[web.clone(), store.into()].into()).len() != 2 {
        return Err("Cannot watch web service readiness.".into());
    }
    let ready = Notification::new().map_err(|e| e.to_string())?;
    let mut current = published_status(store);
    if current.running {
        if current.execution.is_none() {
            if let Some(legacy_pid) =
                super::legacy_daemon::detect_legacy_detached_web_daemon(store, &current)
            {
                current = super::legacy_daemon::stop_legacy_detached_web_daemon(store, legacy_pid)?;
            } else {
                return Err("A web server is running outside the web service. Stop it where it was launched before starting backmux-web.".into());
            }
        } else {
            if !is_current(store, &current)? {
                return Err("The web service execution changed. Check backmux ps.".into());
            }
            if let Ok(invoking_exe) = crate::executable::resolve_installed_self_exe() {
                let saved_prog = saved_managed_program(store, &current);
                if super::upgrade_watch::is_running_stale_managed_binary(
                    &current,
                    &invoking_exe,
                    saved_prog.as_deref(),
                ) {
                    if let Some(cfg) = cfg_override {
                        cfg.validate()?;
                        cfg.save(store)?;
                    }
                    return restart_service(store, project);
                }
            }
            return Ok(current);
        }
    }
    let cfg = match cfg_override {
        Some(cfg) => {
            cfg.validate()?;
            cfg.save(store)?;
            cfg
        }
        None => WebConfigFile::load(store),
    };
    listeners::check(store, &cfg, &current)?;
    let mut host = host(store)?;
    let execution = launch(&mut host, project)?;
    let id = execution.process.id();
    refresh_log_symlink(&web, id);
    // A saved Windows share may require interactive consent for a changed route.
    let timeout = if super::windows::saved(store).is_some() { 120 } else { 8 };
    let deadline = Instant::now() + Duration::from_secs(timeout);
    loop {
        watcher.drain();
        let status = published_status(store);
        let record = observe(&mut host, id)?
            .filter(|r| r.execution.as_ref() == Some(&execution))
            .ok_or("The web service was replaced during startup.")?;
        if record.state != ProcessState::Running {
            return Err(failure(&mut host, &execution));
        }
        if status.running
            && status.execution.as_ref() == Some(&execution)
            && record.pid == status.pid.map(|pid| pid as i32)
        {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Web server is still starting. Run backmux logs {id} for details."
            ));
        }
        ready
            .wait_with(Some(&watcher), Some(deadline))
            .map_err(|e| e.to_string())?;
    }
}

/// Preflight before stopping the exact execution. A name-only restart
/// could select a different program after a rename or a concurrent start.
pub fn restart_service(store: &Path, project: Option<&Path>) -> Result<WebStatusFile, String> {
    super::upgrade_watch::maybe_wait_for_caller_exit();
    let live = read_live_status(store);
    let cfg = WebConfigFile::load(store);
    listeners::check(store, &cfg, &live)?;
    if super::upgrade_watch::should_detach_self_restart(&live) {
        let exe = crate::executable::resolve_installed_self_exe()
            .map_err(|e| format!("Cannot resolve the Backmux executable. {e}"))?;
        let wait_pid = (live.pid != Some(std::process::id())).then(std::process::id);
        super::upgrade_watch::spawn_detached_web_restart(&exe, store, project, wait_pid)?;
        return Ok(live);
    }
    // Keep the old LAN listener available if Windows refuses the replacement.
    if live.running && live.execution.is_some() && cfg.is_local_enabled() && cfg.lan_addr.is_some() {
        super::windows::reconcile(store, &cfg)?;
    }
    stop_record(store)?;
    start_service(store, project, None)
}

pub fn stop_service(store: &Path) -> Result<WebStatusFile, String> {
    let status = stop_record(store)?;
    super::windows::disable(store)?;
    Ok(status)
}

fn stop_record(store: &Path) -> Result<WebStatusFile, String> {
    let current = published_status(store);
    // A native start can have a process record before it has a listener.
    // A running listener must match its launch exactly. A stopped or absent
    // status cannot select a process, so resolve the managed name instead.
    let mut host = host(store)?;
    let record = if current.running {
        if current.execution.is_none() {
            if let Some(legacy_pid) =
                super::legacy_daemon::detect_legacy_detached_web_daemon(store, &current)
            {
                return super::legacy_daemon::stop_legacy_detached_web_daemon(store, legacy_pid);
            }
            return Err(
                "This server was started outside the web service. Stop it where it was launched."
                    .into(),
            );
        }
        let execution = current.execution.as_ref().ok_or(
            "This server was started outside the web service. Stop it where it was launched.",
        )?;
        observe(&mut host, execution.process.id())?
            .filter(|r| {
                r.execution.as_ref() == Some(execution)
                    && r.pid == current.pid.map(|pid| pid as i32)
            })
            .ok_or("The web service execution changed. Check backmux ps.")?
    } else {
        match observe(&mut host, NAME)? {
            Some(record) if record.state == ProcessState::Running => record,
            _ => return Ok(current),
        }
    };
    let execution = record
        .execution
        .as_ref()
        .ok_or("Missing web execution identity.")?;
    let info = host
        .call("process.inspect", json!({"target":record.id}), None)
        .map_err(|e| e.to_string())?;
    let program = info.body["data"]["record"]["observed"]["argv"].as_array();
    if !is_managed_web_argv(program)
        || record.kind != "Service"
        || !record.records_exit
        || info.body["data"]["execution"] != json!(execution)
    {
        return Err("The web service no longer matches its status. Check backmux ps.".into());
    }
    let stopped = host
        .terminate(
            Termination::Stop,
            TerminationTarget::Execution(execution.clone()),
        )
        .map_err(diagnostic)?;
    if stopped.cli_status != 0 {
        return Err(format!(
            "Cannot stop the web service. {}",
            stopped.stderr.trim()
        ));
    }
    host.wait_execution(execution, Duration::from_secs(5))
        .map_err(diagnostic)?;
    Ok(read_live_status(store))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_web_argv_matches_across_binary_path_changes() {
        let old = json!([
            "/opt/homebrew/Cellar/backmux/0.7.1/bin/backmux",
            "web",
            "--managed"
        ]);
        let local = json!(["/tmp/build/backmux", "web", "--managed"]);
        assert!(is_managed_web_argv(old.as_array()));
        assert!(is_managed_web_argv(local.as_array()));

        for other in [
            json!(["", "web", "--managed"]),
            json!(["/usr/bin/python3", "app.py"]),
            json!([
                "/usr/local/bin/backmux",
                "web",
                "--http-only",
                "127.0.0.1:8787"
            ]),
            json!(["/usr/local/bin/backmux", "web"]),
        ] {
            assert!(
                !is_managed_web_argv(other.as_array()),
                "unexpected match: {other}"
            );
        }
        assert!(!is_managed_web_argv(None));
    }

    #[test]
    fn refresh_log_symlink_replaces_stale_symlink_without_touching_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let web = dir.path().join("web");
        fs::create_dir_all(&web).unwrap();

        refresh_log_symlink(&web, "aaaa11112222");
        assert_eq!(
            fs::read_link(web.join("server.log")).unwrap(),
            PathBuf::from("../aaaa11112222.log")
        );

        // Stale symlink after rename/recreate is updated to the new process ID.
        refresh_log_symlink(&web, "bbbb33334444");
        assert_eq!(
            fs::read_link(web.join("server.log")).unwrap(),
            PathBuf::from("../bbbb33334444.log")
        );

        // A regular log file from a previous release is preserved.
        fs::remove_file(web.join("server.log")).unwrap();
        fs::write(web.join("server.log"), "legacy log").unwrap();
        refresh_log_symlink(&web, "cccc55556666");
        assert!(!fs::symlink_metadata(web.join("server.log"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            fs::read_to_string(web.join("server.log")).unwrap(),
            "legacy log"
        );
    }
}
