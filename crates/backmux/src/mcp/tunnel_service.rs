//! Process-manager service lifecycle and CLI dispatcher for `backmux-mcp-tunnel` (#202).
//!
//! Supervises `[backmux, "mcp", "tunnel", "--managed"]` as a retained, exit-tracked
//! Backmux `Service` via `api::Host` + `DirWatcher` + `Notification` (zero orphan PID
//! files, zero `sleep` polling).
use super::todo_server::TodoMcpRole;
use super::tunnel::{
    has_tunnel_secret, now_unix, store_tunnel_secret, TunnelConfigFile, TunnelDiagCategory,
    TunnelDiagnostics, TunnelSetupLinks, TunnelStatusFile, TunnelTargetMode, CHATGPT_PLUGINS_URL,
    OPENAI_TUNNEL_SETTINGS_URL, SERVICE_NAME,
};
use crate::api::{
    launch::{LaunchMode, LaunchPlan, Termination, TerminationTarget},
    Config, ExecutionRef, Host, LaunchSetting, ProcessObservation, ProcessState, RecordEdit, Reply,
};
use crate::events::{DirWatcher, Notification};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub(crate) fn canonical_store(store: &Path) -> PathBuf {
    fs::canonicalize(store).unwrap_or_else(|_| store.to_path_buf())
}

pub(crate) fn manager_host(store: &Path) -> Result<Host, String> {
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
        .unwrap_or("The process manager could not complete the MCP tunnel service operation.")
        .trim()
        .into()
}

pub(crate) fn observe(host: &mut Host, target: &str) -> Result<Option<ProcessObservation>, String> {
    match host.observe_process(target) {
        Ok(record) => Ok(Some(record)),
        Err(reply) if reply.body["error"]["code"] == "not_found" => Ok(None),
        Err(reply) => Err(diagnostic(reply)),
    }
}

fn is_managed_tunnel_argv(argv: Option<&Vec<Value>>) -> bool {
    matches!(
        argv.map(Vec::as_slice),
        Some([prog, mcp, tunnel, flag])
            if prog.as_str().is_some_and(|s| !s.is_empty())
                && mcp == "mcp"
                && tunnel == "tunnel"
                && flag == "--managed"
    )
}

/// Read live tunnel status, reconciling against PID & process-manager execution state.
pub fn read_live_tunnel_status(store_dir: &Path) -> TunnelStatusFile {
    let cfg = TunnelConfigFile::load(store_dir);
    let mut st: TunnelStatusFile = fs::read(TunnelStatusFile::path(store_dir))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    st.links = TunnelSetupLinks::for_store(store_dir, &cfg);
    st.connected.relay_url = cfg.relay_url.clone();
    st.connected.tunnel_name = cfg.tunnel_name.clone();
    if st.running.active {
        let alive = st.running.pid.is_some_and(pid_alive)
            && st.running.execution.as_ref().is_some_and(|exec| {
                let Ok(mut host) = manager_host(store_dir) else {
                    return false;
                };
                let Ok(Some(record)) = observe(&mut host, exec.process.id()) else {
                    return false;
                };
                let Ok(info) = host.call(
                    "process.inspect",
                    json!({"target": exec.process.id()}),
                    None,
                ) else {
                    return false;
                };
                record.state == ProcessState::Running
                    && record.kind == "Service"
                    && record.records_exit
                    && record.execution.as_ref() == Some(exec)
                    && record.pid.map(|pid| pid as u32) == st.running.pid
                    && is_managed_tunnel_argv(info.body["data"]["record"]["argv"].as_array())
            });
        if !alive {
            st.running.active = false;
            st.connected.active = false;
            if matches!(
                st.diagnostics.category,
                TunnelDiagCategory::Healthy | TunnelDiagCategory::Starting
            ) {
                st.diagnostics.category = TunnelDiagCategory::Stopped;
                st.diagnostics.message =
                    "The process manager reports that the tunnel execution has stopped.".into();
            }
        }
    }
    if st.running.active {
        super::tunnel_runtime::refresh_health(store_dir, &mut st);
    }
    st
}

fn launch_managed(
    host: &mut Host,
    store: &Path,
    project: Option<&Path>,
) -> Result<ExecutionRef, String> {
    let exe = fs::canonicalize(crate::executable::resolve_installed_self_exe()?)
        .map_err(|e| format!("Cannot resolve Backmux executable: {e}"))?;
    let exe = exe.to_str().ok_or("Invalid Backmux executable path.")?;
    let argv = vec![
        exe.to_owned(),
        "mcp".into(),
        "tunnel".into(),
        "--managed".into(),
    ];
    let cwd = project
        .map(|p| p.to_str().ok_or("Invalid project path."))
        .transpose()?;
    if let Some(record) = observe(host, SERVICE_NAME)? {
        let target = record.id.id();
        let info = host
            .call("process.inspect", json!({"target": target}), None)
            .map_err(|e| e.to_string())?;
        let saved_argv = info.body["data"]["record"]["argv"].as_array();
        if record.kind != "Service" || !record.records_exit || !is_managed_tunnel_argv(saved_argv) {
            return Err(format!(
                "Another program uses the name {SERVICE_NAME}. Rename it before starting the MCP tunnel."
            ));
        }
        if record.state == ProcessState::Running {
            return record
                .execution
                .ok_or_else(|| "Missing tunnel execution identity.".into());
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
            .ok_or_else(|| "Missing tunnel execution identity.".into());
    }
    let mut plan = LaunchPlan::new(LaunchMode::Service, argv);
    plan.name = Some(SERVICE_NAME.into());
    plan.env.insert(
        "BACKMUX_MCP_STORE".into(),
        canonical_store(store)
            .to_str()
            .ok_or("Invalid store path.")?
            .into(),
    );
    plan.cwd = cwd.map(String::from);
    plan.track_exit = true;
    Ok(host.launch(plan).map_err(diagnostic)?.execution)
}

/// Start `backmux-mcp-tunnel` via Backmux's process manager and wait event-driven for connection.
pub fn start_tunnel_service(
    store_dir: &Path,
    project: Option<&Path>,
) -> Result<TunnelStatusFile, String> {
    let mut cfg = TunnelConfigFile::load(store_dir);
    if let Some(p) = project {
        cfg.project = Some(p.display().to_string());
    }
    cfg.validate()?;
    if cfg.tunnel_id.is_empty() {
        return Err("Configure --tunnel-id before starting the official tunnel-client.".into());
    }
    cfg.save(store_dir)?;
    if !has_tunnel_secret(store_dir, &cfg.vault_secret) {
        return Err(format!(
            "Missing runtime API key in Backmux Vault ('{}'). Select the workspace-associated tunnel at {OPENAI_TUNNEL_SETTINGS_URL} and save it via `backmux vault create {}` or `backmux mcp tunnel configure --token-stdin`.",
            cfg.vault_secret, cfg.vault_secret
        ));
    }
    let web_dir = store_dir.join("web");
    fs::create_dir_all(&web_dir).map_err(|e| e.to_string())?;
    let _ = fs::set_permissions(&web_dir, fs::Permissions::from_mode(0o700));

    let mut watcher = DirWatcher::new();
    if watcher.sync_dirs(&[web_dir, store_dir.into()].into()).len() != 2 {
        return Err("Cannot watch MCP tunnel service readiness.".into());
    }
    let ready = Notification::new().map_err(|e| e.to_string())?;

    let current = read_live_tunnel_status(store_dir);
    if current.running.active && current.connected.active {
        return Ok(current);
    }

    let mut host = manager_host(store_dir)?;
    let execution = launch_managed(&mut host, store_dir, project)?;
    let id = execution.process.id();
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        watcher.drain();
        let st = read_live_tunnel_status(store_dir);
        let record = observe(&mut host, id)?
            .filter(|r| r.execution.as_ref() == Some(&execution))
            .ok_or("The MCP tunnel service was replaced during startup.")?;
        if st.running.execution.as_ref() == Some(&execution)
            && st.running.active
            && super::tunnel_runtime::health_url_file(store_dir).is_file()
        {
            return Ok(st);
        }
        if record.state != ProcessState::Running {
            let msg = if st.running.execution.as_ref() == Some(&execution)
                && !st.diagnostics.message.is_empty()
            {
                st.diagnostics.message
            } else {
                format!("MCP tunnel exited during startup. Run backmux logs {id} for details.")
            };
            return Err(msg);
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "MCP tunnel is still connecting. Run backmux logs {id} for details."
            ));
        }
        ready
            .wait_with(Some(&watcher), Some(deadline))
            .map_err(|e| e.to_string())?;
    }
}

pub fn stop_tunnel_service(store_dir: &Path) -> Result<TunnelStatusFile, String> {
    let mut host = manager_host(store_dir)?;
    if let Some(record) = observe(&mut host, SERVICE_NAME)? {
        let info = host
            .call("process.inspect", json!({"target": record.id.id()}), None)
            .map_err(|e| e.to_string())?;
        if record.kind != "Service"
            || !is_managed_tunnel_argv(info.body["data"]["record"]["argv"].as_array())
        {
            return Err("The named process is not the managed MCP tunnel service.".into());
        }
        if record.state == ProcessState::Running {
            if let Some(exec) = record.execution {
                let stopped = host
                    .terminate(
                        Termination::Stop,
                        TerminationTarget::Execution(exec.clone()),
                    )
                    .map_err(diagnostic)?;
                if stopped.cli_status != 0 {
                    return Err(format!("Cannot stop MCP tunnel: {}", stopped.stderr.trim()));
                }
                host.wait_execution(&exec, Duration::from_secs(5))
                    .map_err(diagnostic)?;
            }
        }
    }
    let mut st = read_live_tunnel_status(store_dir);
    st.running.active = false;
    st.connected.active = false;
    st.diagnostics = TunnelDiagnostics {
        category: TunnelDiagCategory::Stopped,
        http_status: None,
        message: "Tunnel stopped by operator.".into(),
        updated_unix: now_unix(),
    };
    st.updated_unix = now_unix();
    let _ = st.save(store_dir);
    Ok(st)
}

pub fn restart_tunnel_service(
    store_dir: &Path,
    project: Option<&Path>,
) -> Result<TunnelStatusFile, String> {
    let _ = stop_tunnel_service(store_dir)?;
    start_tunnel_service(store_dir, project)
}

/// Apply JSON updates onto `TunnelConfigFile` (storing optional `token` strictly in `Vault`).
pub fn apply_tunnel_config_patch(
    store_dir: &Path,
    args: &Value,
) -> Result<TunnelConfigFile, String> {
    let mut cfg = TunnelConfigFile::load(store_dir);
    if let Some(v) = args["relay_url"].as_str() {
        cfg.relay_url = v.trim().to_string();
    }
    if let Some(v) = args["tunnel_id"].as_str() {
        cfg.tunnel_id = v.trim().to_string();
    }
    if let Some(v) = args["client_path"].as_str() {
        cfg.client_path = v.trim().to_string();
    }
    if let Some(v) = args["tunnel_name"].as_str() {
        cfg.tunnel_name = v.trim().to_string();
    }
    if let Some(v) = args["vault_secret"].as_str() {
        cfg.vault_secret = v.trim().to_string();
    }
    if let Some(v) = args["target_mode"].as_str() {
        cfg.target_mode = TunnelTargetMode::parse(v)?;
    }
    if args.get("local_http_url").is_some() {
        cfg.local_http_url = args["local_http_url"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if args.get("project").is_some() {
        cfg.project = args["project"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some(v) = args["role"].as_str() {
        cfg.role = TodoMcpRole::parse(v)?;
    }
    if args.get("organization_id").is_some() {
        cfg.organization_id = args["organization_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if args.get("openai_project_id").is_some() {
        cfg.openai_project_id = args["openai_project_id"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if args.get("ca_cert_path").is_some() {
        cfg.ca_cert_path = args["ca_cert_path"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    cfg.validate()?;
    if let Some(tok) = args["token"].as_str().filter(|s| !s.trim().is_empty()) {
        store_tunnel_secret(store_dir, &cfg.vault_secret, tok)?;
    }
    cfg.save(store_dir)?;
    Ok(cfg)
}

/// CLI entry point for `backmux mcp tunnel ...`.
pub fn run_tunnel_cli(store_dir: &Path, cwd: &Path, args: &[String]) -> Result<i32, String> {
    if args == ["--stdio-target"] {
        super::tunnel_runtime::run_stdio_target(store_dir, cwd)?;
        return Ok(0);
    }
    if args == ["--managed"] {
        super::tunnel_runtime::run_managed_tunnel(store_dir, cwd)?;
        return Ok(0);
    }
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let json_out = args.iter().any(|a| a == "--json");
    match sub {
        "status" => {
            let st = read_live_tunnel_status(store_dir);
            let cfg = TunnelConfigFile::load(store_dir);
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"status": st, "config": cfg})).unwrap()
                );
            } else {
                println!(
                    "OpenAI Secure MCP Tunnel ({})\n  running:    {}\n  connected:  {} ({})\n  target:     {}\n  discovery:  {} ({} tools)\n  last_call:  {}\n  diagnostic: {:?} — {}\n  vault key:  {} (present: {})\n  tunnels:    {}\n  chatgpt:    {}",
                    cfg.tunnel_name,
                    st.running.active,
                    st.connected.active,
                    cfg.relay_url,
                    cfg.target_mode.as_str(),
                    st.discovery.completed,
                    st.discovery.tool_count,
                    st.last_call.tool.as_deref().unwrap_or("none"),
                    st.diagnostics.category,
                    st.diagnostics.message,
                    cfg.vault_secret,
                    st.links.credential_present,
                    OPENAI_TUNNEL_SETTINGS_URL,
                    CHATGPT_PLUGINS_URL,
                );
            }
            Ok(0)
        }
        "configure" => {
            let mut patch = json!({});
            let mut read_stdin_tok = false;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => {}
                    "--token-stdin" => read_stdin_tok = true,
                    "--relay-url" if i + 1 < args.len() => {
                        patch["relay_url"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--tunnel-id" | "--client" if i + 1 < args.len() => {
                        let key = if args[i] == "--tunnel-id" { "tunnel_id" } else { "client_path" };
                        patch[key] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--name" if i + 1 < args.len() => {
                        patch["tunnel_name"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--secret" if i + 1 < args.len() => {
                        patch["vault_secret"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--target" if i + 1 < args.len() => {
                        patch["target_mode"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--http-url" if i + 1 < args.len() => {
                        patch["local_http_url"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--project" | "-C" if i + 1 < args.len() => {
                        patch["project"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--role" if i + 1 < args.len() => {
                        patch["role"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--org" if i + 1 < args.len() => {
                        patch["organization_id"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--openai-project" if i + 1 < args.len() => {
                        patch["openai_project_id"] = json!(args[i + 1]);
                        i += 1;
                    }
                    "--ca-cert" if i + 1 < args.len() => {
                        patch["ca_cert_path"] = json!(args[i + 1]);
                        i += 1;
                    }
                    other => {
                        return Err(format!(
                            "Unknown `backmux mcp tunnel configure` option '{other}'."
                        ))
                    }
                }
                i += 1;
            }
            if read_stdin_tok {
                let mut raw = String::new();
                io::stdin().read_to_string(&mut raw).map_err(|e| e.to_string())?;
                patch["token"] = json!(raw.trim());
            }
            let cfg = apply_tunnel_config_patch(store_dir, &patch)?;
            let st = read_live_tunnel_status(store_dir);
            if json_out {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"config": cfg, "links": st.links}))
                        .unwrap()
                );
            } else {
                println!(
                    "Configured MCP tunnel '{}' (target: {}, vault secret: '{}', present: {}).",
                    cfg.tunnel_name,
                    cfg.target_mode.as_str(),
                    cfg.vault_secret,
                    st.links.credential_present
                );
            }
            Ok(0)
        }
        "start" | "restart" => {
            let mut proj_override: Option<PathBuf> = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--json" => {}
                    "--project" | "-C" if i + 1 < args.len() => {
                        proj_override = Some(PathBuf::from(&args[i + 1]));
                        i += 1;
                    }
                    other => {
                        return Err(format!(
                            "Unknown `backmux mcp tunnel {sub}` option '{other}'."
                        ))
                    }
                }
                i += 1;
            }
            let target_proj = proj_override.as_deref().or_else(|| {
                if TunnelConfigFile::load(store_dir).project.is_none() { Some(cwd) } else { None }
            });
            let st = if sub == "restart" {
                restart_tunnel_service(store_dir, target_proj)?
            } else {
                start_tunnel_service(store_dir, target_proj)?
            };
            if json_out {
                println!("{}", serde_json::to_string_pretty(&st).unwrap());
            } else {
                println!(
                    "MCP tunnel '{}' running: {}; connected: {}. {}",
                    st.connected.tunnel_name, st.running.active, st.connected.active, st.diagnostics.message
                );
            }
            Ok(0)
        }
        "stop" => {
            let st = stop_tunnel_service(store_dir)?;
            if json_out {
                println!("{}", serde_json::to_string_pretty(&st).unwrap());
            } else {
                println!("MCP tunnel stopped.");
            }
            Ok(0)
        }
        other => Err(format!(
            "Unknown `backmux mcp tunnel` subcommand '{other}' (expected status, configure, start, stop, or restart)."
        )),
    }
}
