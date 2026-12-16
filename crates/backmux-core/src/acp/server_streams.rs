//! Background stream-based ACP broker spawners (`spawn_broker_on_streams*`)
//! and `BrokerHandle` for in-process broker hosting and test harnesses.

use std::fs;
use std::io::BufRead;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::acp::agent_writer::AgentStdinWrite;
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::operator::format_operator_location;
use crate::acp::policy::BrokerPolicy;
use crate::acp::server::{run_broker_on_streams, BrokerEvent, BrokerStreamOptions};
use crate::acp::server_client::MAX_CLIENT_QUEUE_BYTES;
use crate::acp::sock::{bind_unix_socket, lock_broker};
use crate::vault::mask::SecretMasker;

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
    )
}

/// Like `spawn_broker_on_streams`, with an explicit `BrokerPolicy` and `home_dir`.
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
