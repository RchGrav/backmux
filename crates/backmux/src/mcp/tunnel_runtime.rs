//! Launch the official OpenAI tunnel-client under the existing Backmux process record.
//! `exec` preserves the managed PID; its native shutdown owns its stdio child.
use super::todo_server::{TodoMcpConfig, TodoMcpServer};
use super::tunnel::{
    canonical_store, manager_host, now_unix, observe, TunnelConfigFile, TunnelDiagCategory,
    TunnelDiagnostics, TunnelSetupLinks, TunnelStatusFile, TunnelTargetMode,
};
use crate::events::{DirWatcher, Notification};
use crate::vault::Vault;
use serde_json::Value;
use std::env;
use std::io::{self, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub(crate) fn health_url_file(store: &Path) -> PathBuf {
    store.join("web/mcp_tunnel_health.url")
}

fn resolve_project(store: &Path, cwd: &Path, configured: Option<&str>) -> Result<PathBuf, String> {
    let Some(sel) = configured.filter(|s| !s.is_empty()) else {
        return Ok(cwd.into());
    };
    if let Ok(entry) =
        crate::api::projects::resolve_registered_project_strict(store, Some(cwd), sel)
    {
        return Ok(entry.root);
    }
    let path = Path::new(sel);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    path.canonicalize()
        .map_err(|_| "The configured tunnel project is unavailable.".into())
}

fn quote_arg(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Construct argv with secret references only. The runtime key never enters the saved launch plan.
pub(crate) fn client_command(
    cfg: &TunnelConfigFile,
    store: &Path,
    project: &Path,
    executable: &Path,
    token: &str,
) -> Result<Command, String> {
    cfg.validate()?;
    if cfg.tunnel_id.is_empty() {
        return Err("Configure the workspace-associated OpenAI tunnel ID with --tunnel-id.".into());
    }
    let mut cmd = Command::new(&cfg.client_path);
    // Avoid inheriting an unrelated tunnel profile or additional MCP bindings from the shell.
    for (key, _) in env::vars_os() {
        if key.to_str().is_some_and(|s| {
            s.starts_with("CONTROL_PLANE_")
                || s.starts_with("MCP_")
                || s.starts_with("TUNNEL_CLIENT_")
                || s.starts_with("CLOUDFLARED_")
        }) {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(project)
        .env("CONTROL_PLANE_API_KEY", token)
        .env("BACKMUX_MCP_STORE", store)
        .args([
            "run",
            "--control-plane.api-key",
            "env:CONTROL_PLANE_API_KEY",
            "--control-plane.tunnel-id",
            &cfg.tunnel_id,
            "--control-plane.base-url",
            &cfg.relay_url,
            "--health.listen-addr",
            "127.0.0.1:0",
            "--health.url-file",
        ])
        .arg(health_url_file(store))
        .args(["--log.format", "json"]);
    if let Some(ca) = &cfg.ca_cert_path {
        cmd.args(["--ca-bundle", ca]);
    }
    for (header, value) in [
        ("OpenAI-Organization", &cfg.organization_id),
        ("OpenAI-Project", &cfg.openai_project_id),
    ] {
        if let Some(value) = value {
            if value.contains(['\n', '\r']) {
                return Err("Invalid OpenAI account header.".into());
            }
            cmd.args([
                "--control-plane.extra-headers",
                &format!("{header}: {value}"),
            ]);
        }
    }
    match cfg.target_mode {
        TunnelTargetMode::Stdio => {
            let executable = executable
                .to_str()
                .ok_or("Invalid Backmux executable path.")?;
            cmd.args([
                "--mcp.command",
                &format!("{} mcp tunnel --stdio-target", quote_arg(executable)),
                "--mcp.stdio-failure-policy",
                "exit",
            ]);
        }
        TunnelTargetMode::Http => {
            let url = cfg
                .local_http_url
                .as_deref()
                .ok_or("Set --http-url to the authenticated local /mcp/todo endpoint.")?;
            // Forward connector authorization unchanged; never substitute the local operator token.
            cmd.args(["--mcp.server-url", url]);
        }
    }
    Ok(cmd)
}

pub fn run_managed_tunnel(store_dir: &Path, cwd: &Path) -> Result<(), String> {
    let id = env::var("BACKMUX_ID")
        .map_err(|_| "Start the MCP tunnel with `backmux mcp tunnel start`.".to_string())?;
    let inherited_store = env::var_os("BACKMUX_MCP_STORE").map(PathBuf::from);
    let store = canonical_store(inherited_store.as_deref().unwrap_or(store_dir));
    let mut host = manager_host(&store)?;
    let mut watcher = DirWatcher::new();
    if watcher.sync_dirs(&[store.clone()].into()).is_empty() {
        return Err("Cannot watch the MCP tunnel service record.".into());
    }
    let wake = Notification::new().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let record = loop {
        watcher.drain();
        if let Some(record) = observe(&mut host, &id)?
            .filter(|r| r.kind == "Service" && r.pid == Some(std::process::id() as i32))
        {
            break record;
        }
        if Instant::now() >= deadline {
            return Err("Cannot identify managed tunnel execution.".into());
        }
        wake.wait_with(Some(&watcher), Some(deadline))
            .map_err(|e| e.to_string())?;
    };
    let cfg = TunnelConfigFile::load(&store);
    cfg.validate()?;
    let project = resolve_project(&store, cwd, cfg.project.as_deref())?;
    match std::fs::remove_file(health_url_file(&store)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    let mut status = TunnelStatusFile::default();
    status.running.active = true;
    status.running.pid = Some(std::process::id());
    status.running.execution = record.execution;
    status.running.project_root = Some(project.display().to_string());
    status.running.target_mode = cfg.target_mode;
    status.running.started_unix = Some(now_unix());
    status.connected.relay_url = cfg.relay_url.clone();
    status.connected.tunnel_name = cfg.tunnel_name.clone();
    status.links = TunnelSetupLinks::for_store(&store, &cfg);
    status.diagnostics = TunnelDiagnostics {
        category: TunnelDiagCategory::Starting,
        http_status: None,
        message:
            "Starting the official OpenAI tunnel-client; remote discovery is not yet observed."
                .into(),
        updated_unix: now_unix(),
    };
    status.updated_unix = now_unix();
    status.save(&store)?;
    let result = (|| {
        let vault = Vault::open(store.join("vault")).map_err(|e| e.to_string())?;
        let token = vault
            .get(&cfg.vault_secret)
            .filter(|s| !s.is_empty())
            .ok_or("Missing runtime API key in Backmux Vault.")?;
        let executable = env::current_exe().map_err(|e| e.to_string())?;
        let mut cmd = client_command(&cfg, &store, &project, &executable, token)?;
        let error = cmd.exec();
        Err(format!(
            "Cannot execute official tunnel-client: {error}. Install it or configure --client."
        ))
    })();
    status.running.active = false;
    status.diagnostics.category = if status.links.credential_present {
        TunnelDiagCategory::ClientUnavailable
    } else {
        TunnelDiagCategory::CredentialMissing
    };
    if let Err(error) = &result {
        status.diagnostics.message = error.clone();
    }
    status.save(&store)?;
    result
}

/// Private stdio child launched by tunnel-client. Observation contains no arguments or outputs.
pub(crate) fn run_stdio_target(store: &Path, cwd: &Path) -> Result<(), String> {
    let inherited_store = env::var_os("BACKMUX_MCP_STORE").map(PathBuf::from);
    let store = inherited_store.as_deref().unwrap_or(store);
    let cfg = TunnelConfigFile::load(store);
    let project = resolve_project(store, cwd, cfg.project.as_deref())?;
    let mut server_cfg = TodoMcpConfig::new(store.into(), project, cfg.role);
    server_cfg.session_id = format!("tunnel-{}", cfg.tunnel_id);
    server_cfg.client_name = "OpenAI tunnel client".into();
    server_cfg.lock_client_name = true;
    let mut server = TodoMcpServer::open(server_cfg).map_err(|e| e.to_string())?;
    let mut status: TunnelStatusFile = std::fs::read(TunnelStatusFile::path(store))
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default();
    server
        .run_streams_observed(
            BufReader::new(io::stdin().lock()),
            io::stdout(),
            |request, response, elapsed| {
                observe_mcp(&mut status, request, response, elapsed);
                let _ = status.save(store);
            },
        )
        .map_err(|e| e.to_string())
}

pub(crate) fn observe_mcp(
    status: &mut TunnelStatusFile,
    request: &Value,
    response: &Option<Value>,
    elapsed: Duration,
) {
    let method = request["method"].as_str().unwrap_or("");
    if method == "initialize" {
        status.discovery = Default::default();
        status.discovery.client_name = request["params"]["clientInfo"]["name"]
            .as_str()
            .map(str::to_owned);
        status.discovery.protocol_version = response
            .as_ref()
            .and_then(|r| r["result"]["protocolVersion"].as_str())
            .map(str::to_owned);
    } else if method == "tools/list" {
        if let Some(tools) = response
            .as_ref()
            .and_then(|r| r["result"]["tools"].as_array())
        {
            status.discovery.completed = true;
            status.discovery.tools = tools
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect();
            status.discovery.tool_count = tools.len();
            status.discovery.at_unix = Some(now_unix());
        }
    } else if method == "tools/call" && request.get("id").is_some() {
        let ok = response
            .as_ref()
            .is_some_and(|r| r.get("error").is_none() && r["result"]["isError"] != true);
        status.last_call = super::tunnel::TunnelLastCallState {
            completed: response.is_some(), tool: request["params"]["name"].as_str().map(str::to_owned),
            ok: Some(ok), duration_ms: Some(elapsed.as_millis() as u64), at_unix: Some(now_unix()),
            summary: Some("Local MCP response observed; check client response-delivery health for remote receipt.".into()),
        };
    }
    status.updated_unix = now_unix();
}

/// Read the official client's versioned health snapshot on demand, never on a polling timer.
pub(crate) fn refresh_health(store: &Path, status: &mut TunnelStatusFile) {
    status.connected.active = false;
    let Some(url) = std::fs::read_to_string(health_url_file(store)).ok() else {
        return;
    };
    let url = url.trim();
    if super::tunnel::validate_endpoint(url, true).is_err() {
        return;
    }
    let Ok(mut url) = reqwest::Url::parse(url) else {
        return;
    };
    url.set_path("/health");
    let opts = crate::http_client::RequestOpts {
        timeout: Duration::from_millis(750),
        max_bytes: 64 * 1024,
        no_proxy: true,
        ..Default::default()
    };
    match crate::http_client::get_json(url.as_str(), &[], &[("details", "true")], &opts) {
        Ok(health) => apply_health(status, &health),
        Err(_) => {
            status.diagnostics.category = TunnelDiagCategory::Starting;
            status.diagnostics.message =
                "Managed client is running; its health endpoint is not reachable yet.".into();
        }
    }
}

pub(crate) fn apply_health(status: &mut TunnelStatusFile, health: &Value) {
    if health["schema_version"] != 1 {
        return;
    }
    let control = &health["components"]["control-plane"];
    let poll = &control["details"];
    status.connected.active = control["status"] == "ok"
        && poll["last_success"].is_string()
        && poll["consecutive_failures"].as_u64() == Some(0);
    let http = poll["http_status"]
        .as_u64()
        .and_then(|n| u16::try_from(n).ok());
    let mcp = &health["components"]["mcp"];
    status.diagnostics = TunnelDiagnostics {
        category: if matches!(http, Some(401 | 403)) {
            TunnelDiagCategory::ExternalAccountOrWorkspacePermission
        } else if mcp["status"] == "degraded" {
            TunnelDiagCategory::LocalBackmuxUnreachable
        } else if control["status"] == "degraded" {
            TunnelDiagCategory::RelayNetworkError
        } else if status.connected.active {
            TunnelDiagCategory::Healthy
        } else { TunnelDiagCategory::Starting },
        http_status: http,
        message: if matches!(http, Some(401 | 403)) {
            "OpenAI rejected the runtime credential or organization/workspace tunnel permission."
        } else if mcp["status"] == "degraded" {
            "The official client reports a degraded local MCP target; inspect tunnel-client health details."
        } else if status.connected.active {
            "Official client observed successful outbound polling; discovery and tool calls are separate evidence."
        } else {
            "Official client has not reported successful outbound polling; inspect its managed logs and health details."
        }.into(),
        updated_unix: now_unix(),
    };
    let tools = &mcp["details"]["tools_list"];
    // The official client's same-child observation invalidates stale discovery after child replacement.
    if status.running.target_mode == TunnelTargetMode::Stdio {
        status.discovery.completed = tools["ok"] == true && tools["complete"] == true;
        status.discovery.tools = tools["tool_names"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        status.discovery.tool_count = status.discovery.tools.len();
    }
}
