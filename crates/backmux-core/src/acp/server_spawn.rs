//! Harness child-process spawning, vault secret setup, and stderr masking
//! for the durable headless ACP broker server (`backmux acp _serve`).

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::acp::agent_writer::AgentStdinWrite;
use crate::acp::broker::{
    resolve_target, validate_remote_env, write_remote_env_preamble, AcpBrokerConfig,
};
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::harnesses::find_harness;
use crate::acp::server::{run_broker_on_streams, BrokerEvent, BrokerStreamOptions};
use crate::acp::server_client::MAX_CLIENT_QUEUE_BYTES;
use crate::acp::sock::{
    bind_unix_socket, broker_event_log_path, broker_socket_path, connect_unix_socket, lock_broker,
};
use crate::acp::transport::build_ssh_env_command;
use crate::vault::mask::{MaskStream, SecretMasker};
use crate::vault::Vault;

/// Configuration for running the durable headless ACP broker server.
#[derive(Debug, Clone)]
pub struct AcpServerConfig {
    pub id: String,
    pub store_dir: PathBuf,
    pub backmux_bin: Option<String>,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub harness: Option<String>,
    pub role: Option<String>,
    pub command: Vec<String>,
}

fn wait_child_status(child: &mut Child, timeout: Duration) -> (Option<i32>, Option<i32>) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                #[cfg(unix)]
                let sig = st.signal();
                #[cfg(not(unix))]
                let sig = None;
                return (st.code(), sig);
            }
            Err(_) => return (Some(1), None),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    return match child.wait() {
                        Ok(st) => {
                            #[cfg(unix)]
                            let sig = st.signal();
                            #[cfg(not(unix))]
                            let sig = None;
                            (st.code(), sig)
                        }
                        Err(_) => (None, Some(9)),
                    };
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// Takes the broker lock, binds `<store_dir>/console/<id>.acp.sock`, opens
/// the masked `0600` event log, spawns a harness child (local or `--host`),
/// and serves clients until the harness exits. If opening the log or
/// spawning fails, the socket file is removed and the lock released.
pub fn run_acp_server(config: &AcpServerConfig, vault: Option<&Vault>) -> Result<i32, AcpError> {
    let sock_path = broker_socket_path(&config.store_dir, &config.id)?;
    let log_path = broker_event_log_path(&config.store_dir, &config.id)?;

    let broker_cfg = AcpBrokerConfig {
        backmux_bin: config.backmux_bin.clone(),
        backmux_session_id: Some(config.id.clone()),
        host: config.host.clone(),
        cwd: config.cwd.clone(),
        harness: config.harness.clone(),
        command: config.command.clone(),
    };
    let (argv, mut env_pairs) = resolve_target(&broker_cfg, vault)?;
    if let Some(role) = config.role.as_deref().filter(|s| !s.is_empty()) {
        env_pairs.push(("BACKMUX_ROLE".to_string(), role.to_string()));
    }
    let masker = match vault {
        Some(v) => Arc::new(v.masker().map_err(|e| AcpError::Protocol(e.to_string()))?),
        None => Arc::new(
            SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>())
                .map_err(|e| AcpError::Protocol(e.to_string()))?,
        ),
    };

    let mut cmd = if let Some(host) = &config.host {
        validate_remote_env(&env_pairs)?;
        let remote_harness = if config.command.is_empty() {
            config.harness.as_deref().map(|h| find_harness(h).map_or(h, |s| s.name))
        } else {
            None
        };
        build_ssh_env_command(
            host,
            &argv,
            config.cwd.as_deref(),
            env_pairs.len(),
            remote_harness,
        )?
    } else {
        let mut local = Command::new(&argv[0]);
        local.args(&argv[1..]);
        if let Some(dir) = &config.cwd {
            local.current_dir(dir);
        }
        for (k, v) in &env_pairs {
            local.env(k, v);
        }
        local
    };

    let _lock = lock_broker(&sock_path, &config.id)?;
    let listener = bind_unix_socket(&sock_path)?;
    let remove_sock = |e: AcpError| {
        let _ = std::fs::remove_file(&sock_path);
        e
    };
    let event_log =
        EventLog::open_latest_segment(&log_path, Arc::clone(&masker)).map_err(remove_sock)?;

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| remove_sock(AcpError::Io(format!("failed to spawn ACP target: {e}"))))?;

    let mut agent_stdin = child
        .stdin
        .take()
        .ok_or_else(|| AcpError::Io("agent stdin unavailable".to_string()))?;
    if config.host.is_some() && !env_pairs.is_empty() {
        write_remote_env_preamble(&mut agent_stdin, &env_pairs).map_err(remove_sock)?;
    }
    let agent_stdout = child
        .stdout
        .take()
        .ok_or_else(|| AcpError::Io("agent stdout unavailable".to_string()))?;
    let agent_stderr = child
        .stderr
        .take()
        .ok_or_else(|| AcpError::Io("agent stderr unavailable".to_string()))?;

    let stderr_masker = Arc::clone(&masker);
    let stderr_thread = thread::spawn(move || {
        let mut reader = agent_stderr;
        let mut stream = MaskStream::new(stderr_masker);
        let mut err_out = io::stderr();
        let mut buf = [0u8; 8192];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let masked = stream.push(&buf[..n]);
            if !masked.is_empty() {
                let _ = err_out.write_all(&masked);
                let _ = err_out.flush();
            }
        }
        let tail = stream.finish();
        if !tail.is_empty() {
            let _ = err_out.write_all(&tail);
            let _ = err_out.flush();
        }
    });

    let effective_cwd = config.cwd.clone().unwrap_or_else(|| {
        std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "/".to_string())
    });

    let exit_slot = Arc::new(Mutex::new((None, None)));
    let exit_slot_cb = Arc::clone(&exit_slot);
    let child_slot = Arc::new(Mutex::new(Some(child)));
    let child_cb = Arc::clone(&child_slot);

    let opts = BrokerStreamOptions {
        backmux_bin: config.backmux_bin.clone(),
        host: config.host.clone(),
        store_dir: config.store_dir.clone(),
        broker_id: config.id.clone(),
        cwd: effective_cwd,
        role: config.role.clone(),
        max_client_queue_bytes: MAX_CLIENT_QUEUE_BYTES,
        ready_tx: None,
        notify_ready_before_handshake: false,
        on_agent_eof: Some(Box::new(move || {
            let status = child_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_mut()
                .map(|c| wait_child_status(c, Duration::from_secs(2)))
                .unwrap_or((Some(0), None));
            *exit_slot_cb.lock().unwrap_or_else(|e| e.into_inner()) = status;
            status
        })),
    };

    let res = run_broker_on_streams(
        BufReader::new(agent_stdout),
        agent_stdin,
        listener,
        sock_path,
        event_log,
        masker,
        opts,
    );

    let mut remaining = child_slot.lock().unwrap_or_else(|e| e.into_inner());
    let (code, sig) = {
        let recorded = *exit_slot.lock().unwrap_or_else(|e| e.into_inner());
        if recorded.0.is_some() || recorded.1.is_some() {
            recorded
        } else if let Some(c) = remaining.as_mut() {
            wait_child_status(c, Duration::from_secs(2))
        } else {
            (Some(0), None)
        }
    };
    let _ = stderr_thread.join();
    res?;
    Ok(code.or_else(|| sig.map(|s| 128 + s)).unwrap_or(1))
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
        let _ = connect_unix_socket(&self.socket_path);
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
        cwd,
        role: None,
        max_client_queue_bytes: MAX_CLIENT_QUEUE_BYTES,
        ready_tx: Some(ready_tx),
        notify_ready_before_handshake: early_accept,
        on_agent_eof: None,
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
