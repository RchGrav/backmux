//! Harness child-process spawning, vault secret setup, and stderr masking
//! for the durable headless ACP broker server (`backmux acp _serve`).

use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::acp::agent_writer::AgentStdinWrite;
use crate::acp::broker::{resolve_target, AcpBrokerConfig};
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::operator::{format_operator_location, validate_role};
use crate::acp::policy::BrokerPolicy;
use crate::acp::server::{run_broker_on_streams, BrokerEvent, BrokerStreamOptions};
use crate::acp::server_client::MAX_CLIENT_QUEUE_BYTES;
use crate::acp::server_sandbox::{
    reject_pending_clients, spawn_agent_process, want_local_sandbox, SandboxSpawnFn,
};
use crate::acp::sock::{
    bind_unix_socket, broker_event_log_path, broker_socket_path, lock_broker,
};
use crate::acp::transport::resolve_backmux_bin;
use crate::mcp::bridge::{CallerSandboxPolicy, McpBridgeHandle};
#[cfg(not(target_os = "macos"))]
use crate::mcp::bridge::SANDBOX_MCP_BRIDGE_SOCK;
use crate::mcp::registry::McpRegistry;
use crate::vault::mask::{MaskStream, SecretMasker};
use crate::vault::Vault;

/// Configuration for running the durable headless ACP broker server.
#[derive(Clone)]
pub struct AcpServerConfig {
    pub id: String,
    pub store_dir: PathBuf,
    pub backmux_bin: Option<String>,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub harness: Option<String>,
    pub role: Option<String>,
    pub command: Vec<String>,
    pub policy: BrokerPolicy,
    /// `Some(true)` forces `--sandbox`, `Some(false)` forces `--no-sandbox`,
    /// `None` follows `policy`'s `sandbox` setting.
    pub sandbox: Option<bool>,
    /// Policy name passed to the C sandbox launcher so sandbox options apply.
    pub sandbox_policy_name: Option<String>,
    /// Optional C sandbox child launcher callback (populated by `ffi_acp`).
    pub sandbox_spawn: Option<SandboxSpawnFn>,
}

impl fmt::Debug for AcpServerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpServerConfig")
            .field("id", &self.id)
            .field("store_dir", &self.store_dir)
            .field("host", &self.host)
            .field("cwd", &self.cwd)
            .field("harness", &self.harness)
            .field("command", &self.command)
            .field("policy", &self.policy)
            .field("sandbox", &self.sandbox)
            .field("sandbox_policy_name", &self.sandbox_policy_name)
            .field("has_sandbox_spawn", &self.sandbox_spawn.is_some())
            .finish()
    }
}

/// Takes the broker lock, binds `<store_dir>/console/<id>.acp.sock`, opens
/// the masked `0600` event log, spawns a harness child (sandboxed locally when
/// enabled, falling back safely to unsandboxed + `Ask` if the sandbox cannot
/// start, or over `--host`), and serves clients until the harness exits.
pub fn run_acp_server(config: &AcpServerConfig, vault: Option<&Vault>) -> Result<Option<i32>, AcpError> {
    run_with_credentials(config, vault, &[], None)
}

pub(crate) fn run_with_credentials(
    config: &AcpServerConfig, vault: Option<&Vault>, refs: &[&str],
    system_prompt: Option<String>,
) -> Result<Option<i32>, AcpError> {
    validate_role(config.role.as_deref())?;
    let sock_path = broker_socket_path(&config.store_dir, &config.id)?;
    let log_path = broker_event_log_path(&config.store_dir, &config.id)?;

    let broker_cfg = AcpBrokerConfig {
        backmux_bin: config.backmux_bin.clone(),
        backmux_session_id: Some(config.id.clone()),
        host: config.host.clone(),
        cwd: config.cwd.clone(),
        harness: config.harness.clone(),
        role: config.role.clone(),
        command: config.command.clone(),
    };
    let route = if config.command.first().is_some_and(|a| a == "@backmux-route") {
        if config.host.is_some() || config.command.len()!=2 || !refs.is_empty() {
            return Err(AcpError::Protocol("Routed sessions require a local harness without secret overrides.".into()));
        }
        Some(serde_json::from_str::<crate::bmux::gateway::Route>(&config.command[1])
            .map_err(|_| AcpError::Protocol("Invalid model route.".into()))?)
    } else { None };
    let (mut argv, mut env_pairs) = if route.is_some() {
        let home = crate::acp::registry::resolve_home_dir().map_err(AcpError::Protocol)?;
        crate::acp::registry::resolve_installed_agent(config.harness.as_deref().unwrap_or(""), &std::env::var("PATH").unwrap_or_default(), &home)
            .ok_or_else(|| AcpError::Protocol("Install the selected ACP adapter first.".into()))?
    } else { resolve_target(&broker_cfg, vault)? };
    for mapping in refs {
        let (key, name) = mapping.split_once('=')
            .ok_or_else(|| AcpError::Protocol("Use ENV=NAME for a credential.".into()))?;
        if key.is_empty() || key.starts_with("BACKMUX_") || !key.bytes().enumerate().all(|(i,b)| {
            b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()
        }) {
            return Err(AcpError::Protocol("Invalid harness environment variable.".into()));
        }
        let value = vault.and_then(|v| v.get(name))
            .ok_or_else(|| AcpError::Protocol(format!("No vault credential for {key}.")))?;
        env_pairs.retain(|(var, _)| var != key);
        env_pairs.push((key.to_owned(), value.to_owned()));
    }
    if let Some(role) = config.role.as_deref().filter(|s| !s.is_empty()) { env_pairs.push(("BACKMUX_ROLE".to_string(), role.to_string())); }
    let masker = match vault {
        Some(v) => Arc::new(v.masker().map_err(|e| AcpError::Protocol(e.to_string()))?),
        None => Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).map_err(|e| AcpError::Protocol(e.to_string()))?),
    };
    let _lock = lock_broker(&sock_path, &config.id)?;
    let listener = bind_unix_socket(&sock_path)?;
    let remove_sock = |e: AcpError| {
        reject_pending_clients(&listener, &e);
        let _ = std::fs::remove_file(&sock_path);
        e
    };
    let event_log = EventLog::open_latest_segment(&log_path, Arc::clone(&masker)).map_err(remove_sock)?;
    let effective_cwd = match (&config.cwd, &config.host) {
        (Some(dir), _) => dir.clone(),
        (None, Some(host)) => super::transport::remote_directory(host).map_err(remove_sock)?,
        _ => std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "/".to_string()),
    };

    let shared_policy = Arc::new(Mutex::new(config.policy.clone()));
    let mut mcp_bridge = if want_local_sandbox(config) && config.sandbox_spawn.is_some() {
        let bin = resolve_backmux_bin(config.backmux_bin.as_deref(), None)
            .unwrap_or_else(|| "backmux".to_string());
        let vp = config.store_dir.join("vault");
        let vault_path = vp.exists().then_some(vp);
        let launch_policy_name = config.sandbox_policy_name.clone().or_else(|| match &config.policy {
            BrokerPolicy::Named(spec) => Some(spec.name.clone()),
            _ => None,
        });
        let caller_sandbox = CallerSandboxPolicy {
            sandboxed: true,
            operator: crate::acp::operator::is_operator_role(config.role.as_deref()),
            launch_policy_name,
            live_policy: Some(Arc::clone(&shared_policy)),
            cwd: Some(PathBuf::from(&effective_cwd)),
            delegated_ids: Default::default(),
        };
        Some(
            McpBridgeHandle::start(
                &config.store_dir,
                &config.id,
                bin,
                McpRegistry::default_path(),
                vault_path,
                caller_sandbox,
            )
            .map_err(|e| remove_sock(AcpError::Io(format!("failed to start MCP bridge: {e}"))))?,
        )
    } else {
        None
    };
    let bridge_dir_str = mcp_bridge
        .as_ref()
        .map(|b| b.host_dir().to_string_lossy().into_owned());

    let gateway = route.as_ref().map(|route| crate::bmux::gateway::harness::attach(
        &config.store_dir, &config.id, config.harness.as_deref().unwrap_or(""),
        config.backmux_bin.as_deref(), bridge_dir_str.as_deref(), route.clone(), &mut argv, &mut env_pairs,
    )).transpose().map_err(|e|remove_sock(AcpError::Protocol(e)))?;
    let spawned =
        spawn_agent_process(config, &argv, &env_pairs, bridge_dir_str.as_deref()).map_err(remove_sock)?;
    *shared_policy.lock().unwrap_or_else(|e| e.into_inner()) = spawned.effective_policy.clone();
    if !spawned.sandboxed {
        mcp_bridge = None;
    }
    #[cfg(target_os = "macos")]
    let mcp_bridge_sock = mcp_bridge
        .as_ref()
        .map(|b| b.sock_path().to_string_lossy().into_owned());
    #[cfg(not(target_os = "macos"))]
    let mcp_bridge_sock = mcp_bridge
        .as_ref()
        .map(|_| SANDBOX_MCP_BRIDGE_SOCK.to_string());
    let agent_stdin = spawned.stdin;
    let agent_stdout = spawned.stdout;
    let agent_stderr = spawned.stderr;

    let stderr_masker = Arc::clone(&masker);
    let stderr_tail = Arc::new(Mutex::new(String::new()));
    let stderr_tail_bg = Arc::clone(&stderr_tail);
    let (stderr_done_tx, stderr_done_rx) = mpsc::sync_channel::<()>(1);
    let _stderr_thread = thread::spawn(move || {
        let mut reader = agent_stderr;
        let mut stream = MaskStream::new(stderr_masker);
        let mut err_out = io::stderr();
        let mut buf = [0u8; 8192];
        let record = |chunk: &[u8]| {
            let s = String::from_utf8_lossy(chunk);
            let mut tail = stderr_tail_bg.lock().unwrap_or_else(|e| e.into_inner());
            tail.push_str(&s);
            if tail.len() > 2048 {
                let mut cut = tail.len() - 2048;
                while cut < tail.len() && !tail.is_char_boundary(cut) {
                    cut += 1;
                }
                tail.drain(..cut);
            }
        };
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let masked = stream.push(&buf[..n]);
            if !masked.is_empty() {
                record(&masked);
                let _ = err_out.write_all(&masked);
                let _ = err_out.flush();
            }
        }
        let tail = stream.finish();
        if !tail.is_empty() {
            record(&tail);
            let _ = err_out.write_all(&tail);
            let _ = err_out.flush();
        }
        let _ = stderr_done_tx.try_send(());
    });
    let stderr_done = Arc::new(Mutex::new(Some(stderr_done_rx)));
    let stderr_done_hs = Arc::clone(&stderr_done);
    let stderr_tail_hs = Arc::clone(&stderr_tail);

    let exit_slot = Arc::new(Mutex::new((None, None)));
    let exit_slot_cb = Arc::clone(&exit_slot);
    let proc_slot = Arc::new(Mutex::new(Some(spawned.process)));
    let proc_cb = Arc::clone(&proc_slot);
    let proc_hs = Arc::clone(&proc_slot);
    let exit_hs = Arc::clone(&exit_slot);

    let home_dir = crate::acp::registry::resolve_home_dir().unwrap_or_default();

    #[cfg(unix)]
    let (sig_ready_tx, sig_guard) = {
        let (tx, rx) = mpsc::channel();
        let guard = crate::acp::server_signal::ShutdownSignalGuard::install(rx);
        (guard.is_some().then_some(tx), guard)
    };
    #[cfg(not(unix))]
    let sig_ready_tx = None;

    let op_loc = format_operator_location(config.host.as_deref(), if config.host.is_some() { config.cwd.as_deref() } else { Some(&effective_cwd) });
    let opts = BrokerStreamOptions {
        backmux_bin: config.backmux_bin.clone(),
        host: config.host.clone(),
        store_dir: config.store_dir.clone(),
        broker_id: config.id.clone(),
        cwd: effective_cwd,
        role: config.role.clone(),
        operator_location: op_loc,
        system_prompt,
        max_client_queue_bytes: MAX_CLIENT_QUEUE_BYTES,
        ready_tx: sig_ready_tx,
        notify_ready_before_handshake: true,
        on_agent_eof: Some(Box::new(move || {
            let status = proc_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .map(|p| p.wait_status(Duration::from_secs(2)))
                .unwrap_or((None, None));
            *exit_slot_cb.lock().unwrap_or_else(|e| e.into_inner()) = status;
            status
        })),
        policy: spawned.effective_policy,
        home_dir,
        sandboxed: spawned.sandboxed,
        mcp_bridge_sock,
        shared_policy: Some(shared_policy),
        on_handshake_failed: Some(Box::new(move || {
            // Terminate & reap the agent first with a short bound so a harness
            // that keeps stderr open cannot hang broker shutdown.
            if let Some(p) = proc_hs.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                p.terminate();
                let st = p.wait_status(Duration::from_millis(500));
                *exit_hs.lock().unwrap_or_else(|e| e.into_inner()) = st;
            }
            if let Some(rx) = stderr_done_hs.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = rx.recv_timeout(Duration::from_millis(300));
            }
            let txt = stderr_tail_hs.lock().unwrap_or_else(|e| e.into_inner()).clone();
            (!txt.trim().is_empty()).then_some(txt)
        })),
    };

    let monitor = route.zip(gateway.as_ref()).map(|(route, g)| {
        crate::bmux::gateway::monitor::Monitor::new(route, Arc::clone(&g.stats))
    });
    let res = super::server::run_with_gateway(
        BufReader::new(agent_stdout),
        agent_stdin,
        listener,
        sock_path,
        event_log,
        masker,
        opts,
        monitor,
    );
    #[cfg(unix)]
    drop(sig_guard);
    drop(mcp_bridge);

    let mut remaining = proc_slot.lock().unwrap_or_else(|e| e.into_inner());
    let (code, sig) = {
        let recorded = *exit_slot.lock().unwrap_or_else(|e| e.into_inner());
        if recorded.0.is_some() || recorded.1.is_some() {
            recorded
        } else if let Some(p) = remaining.as_mut() {
            p.terminate();
            p.wait_status(Duration::from_secs(2))
        } else {
            (None, None)
        }
    };
    *remaining = None;
    if let Some(rx) = stderr_done.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = rx.recv_timeout(Duration::from_millis(300));
    }
    res?;
    Ok(code.or_else(|| sig.map(|s| 128 + s)))
}

/// Handle for a background broker started by `spawn_broker_on_streams`.
pub struct BrokerHandle {
    pub shutdown_tx: Sender<BrokerEvent>,
    pub socket_path: PathBuf,
    pub event_log_path: PathBuf,
    join_handle: JoinHandle<Result<(), AcpError>>,
}

impl BrokerHandle {
    pub fn shutdown_and_join(self) -> Result<(), AcpError> {
        let _ = self.shutdown_tx.send(BrokerEvent::Shutdown);
        self.join_handle
            .join()
            .map_err(|_| AcpError::Protocol("ACP broker thread panicked".to_string()))?
    }

    pub fn join(self) -> Result<(), AcpError> {
        self.join_handle
            .join()
            .map_err(|_| AcpError::Protocol("ACP broker thread panicked".to_string()))?
    }
}

/// Spawns `run_broker_on_streams` on a background thread. When `early_accept` is
/// false, waits until the initial agent handshake completes; when true, returns
/// as soon as the socket accept loop is running (before `initialize` finishes).
#[allow(clippy::too_many_arguments)]
pub fn spawn_broker_on_streams_ex<R, W>(
    agent_in: R,
    agent_out: W,
    socket_path: PathBuf,
    event_log_path: PathBuf,
    masker: Arc<SecretMasker>,
    backmux_bin: Option<String>,
    broker_id: String,
    cwd: String,
    early_accept: bool,
) -> Result<BrokerHandle, AcpError>
where
    R: BufRead + Send + 'static,
    W: AgentStdinWrite,
{
    let home_dir = crate::acp::registry::resolve_home_dir().unwrap_or_default();
    spawn_broker_on_streams_inner(
        agent_in,
        agent_out,
        socket_path,
        event_log_path,
        masker,
        backmux_bin,
        broker_id,
        cwd,
        early_accept,
        BrokerPolicy::Ask,
        home_dir,
        false,
    )
}

/// Like `spawn_broker_on_streams`, with an explicit `BrokerPolicy`, `home_dir`,
/// and `sandboxed` flag (for broker policy unit tests).
#[allow(clippy::too_many_arguments)]
pub fn spawn_broker_on_streams_with_policy<R, W>(
    agent_in: R,
    agent_out: W,
    socket_path: PathBuf,
    event_log_path: PathBuf,
    masker: Arc<SecretMasker>,
    backmux_bin: Option<String>,
    broker_id: String,
    cwd: String,
    policy: BrokerPolicy,
    home_dir: PathBuf,
    sandboxed: bool,
) -> Result<BrokerHandle, AcpError>
where
    R: BufRead + Send + 'static,
    W: AgentStdinWrite,
{
    spawn_broker_on_streams_inner(
        agent_in,
        agent_out,
        socket_path,
        event_log_path,
        masker,
        backmux_bin,
        broker_id,
        cwd,
        false,
        policy,
        home_dir,
        sandboxed,
    )
}

#[allow(clippy::too_many_arguments)]
fn spawn_broker_on_streams_inner<R, W>(
    agent_in: R,
    agent_out: W,
    socket_path: PathBuf,
    event_log_path: PathBuf,
    masker: Arc<SecretMasker>,
    backmux_bin: Option<String>,
    broker_id: String,
    cwd: String,
    early_accept: bool,
    policy: BrokerPolicy,
    home_dir: PathBuf,
    sandboxed: bool,
) -> Result<BrokerHandle, AcpError>
where
    R: BufRead + Send + 'static,
    W: AgentStdinWrite,
{
    let lock = lock_broker(&socket_path, &broker_id)?;
    let listener = bind_unix_socket(&socket_path)?;
    let event_log = match EventLog::open_latest_segment(&event_log_path, Arc::clone(&masker)) {
        Ok(log) => log,
        Err(e) => {
            let _ = fs::remove_file(&socket_path);
            return Err(e);
        }
    };
    let (ready_tx, ready_rx) = mpsc::channel();
    let sp = socket_path.clone();
    let store_dir = socket_path
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let opts = BrokerStreamOptions {
        backmux_bin,
        host: None,
        store_dir,
        broker_id,
        cwd: cwd.clone(),
        role: None,
        operator_location: format_operator_location(None, Some(&cwd)),
        system_prompt: None,
        max_client_queue_bytes: MAX_CLIENT_QUEUE_BYTES,
        ready_tx: Some(ready_tx),
        notify_ready_before_handshake: early_accept,
        on_agent_eof: None,
        policy,
        home_dir,
        sandboxed,
        mcp_bridge_sock: None,
        shared_policy: None,
        on_handshake_failed: None,
    };
    let join_handle = thread::spawn(move || {
        let _lock = lock;
        run_broker_on_streams(agent_in, agent_out, listener, sp, event_log, masker, opts)
    });
    let shutdown_tx = ready_rx.recv().map_err(|_| {
        AcpError::Protocol("ACP broker exited before completing initial handshake".to_string())
    })?;
    Ok(BrokerHandle {
        shutdown_tx,
        socket_path,
        event_log_path,
        join_handle,
    })
}

/// Spawns `run_broker_on_streams` on a background thread and waits until the
/// initial agent handshake completes and the broker is accepting clients.
#[allow(clippy::too_many_arguments)]
pub fn spawn_broker_on_streams<R, W>(
    agent_in: R,
    agent_out: W,
    socket_path: PathBuf,
    event_log_path: PathBuf,
    masker: Arc<SecretMasker>,
    backmux_bin: Option<String>,
    broker_id: String,
    cwd: String,
) -> Result<BrokerHandle, AcpError>
where
    R: BufRead + Send + 'static,
    W: AgentStdinWrite,
{
    spawn_broker_on_streams_ex(
        agent_in,
        agent_out,
        socket_path,
        event_log_path,
        masker,
        backmux_bin,
        broker_id,
        cwd,
        false,
    )
}
