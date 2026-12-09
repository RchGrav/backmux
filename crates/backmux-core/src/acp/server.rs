//! Durable headless ACP broker server (`backmux acp _serve`).
//!
//! Owns one harness child process (local or `--host`), runs `initialize` and
//! `session/new` once with `backmux mcp --session <id>` injected (absolute
//! binary path + `"type": "stdio"`), persists a masked `0600` event log at
//! `<store>/logs/<id>.acp`, and serves 1 controller + N read-only observers
//! over `<store>/console/<id>.acp.sock`.

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::json;

use crate::acp::broker::{
    mask_agent_line, resolve_target, validate_remote_env, wait_or_kill_child,
    write_remote_env_preamble, AcpBrokerConfig,
};
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::server_handshake::run_initial_handshake;
pub use crate::acp::server_handshake::resolve_absolute_bin;
use crate::acp::server_state::{BrokerState, ClientId};
use crate::acp::sock::{
    bind_unix_socket, broker_event_log_path, broker_socket_path, connect_unix_socket,
};
use crate::acp::transport::build_ssh_env_command;
use crate::vault::mask::{MaskStream, SecretMasker};
use crate::vault::Vault;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

/// Configuration for running the durable headless ACP broker server.
#[derive(Debug, Clone)]
pub struct AcpServerConfig {
    pub id: String,
    pub store_dir: PathBuf,
    pub backmux_bin: String,
    pub host: Option<String>,
    pub cwd: Option<String>,
    pub harness: Option<String>,
    pub command: Vec<String>,
}

/// Internal events delivered to the single-threaded broker coordinator loop.
pub enum BrokerEvent {
    AgentLine(String),
    AgentEof,
    ClientConnected {
        client_id: ClientId,
        writer: Sender<String>,
    },
    ClientLine {
        client_id: ClientId,
        line: String,
    },
    ClientDisconnected(ClientId),
    Shutdown,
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
}

struct SocketCleanup(PathBuf);

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn spawn_accept_loop(
    listener: UnixListener,
    tx: Sender<BrokerEvent>,
    stopping: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut next_client_id: ClientId = 1;
        for stream_res in listener.incoming() {
            if stopping.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream_res else {
                continue;
            };
            if stopping.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut write_stream) = stream.try_clone() else {
                continue;
            };
            let client_id = next_client_id;
            next_client_id += 1;

            let (client_tx, client_rx) = mpsc::channel::<String>();
            if tx
                .send(BrokerEvent::ClientConnected {
                    client_id,
                    writer: client_tx,
                })
                .is_err()
            {
                break;
            }

            thread::spawn(move || {
                for line in client_rx {
                    if write_stream
                        .write_all(line.as_bytes())
                        .and_then(|_| write_stream.write_all(b"\n"))
                        .and_then(|_| write_stream.flush())
                        .is_err()
                    {
                        break;
                    }
                }
                let _ = write_stream.shutdown(std::net::Shutdown::Both);
            });

            let reader_tx = tx.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                loop {
                    match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES) {
                        Ok(BoundedLine::Eof) | Err(_) => break,
                        Ok(BoundedLine::Oversized | BoundedLine::InvalidUtf8) => {
                            let bad = json!({
                                "jsonrpc": "2.0",
                                "id": null,
                                "error": {
                                    "code": -32700,
                                    "message": "parse error: oversized or invalid UTF-8 JSON-RPC line"
                                }
                            });
                            let _ = reader_tx.send(BrokerEvent::ClientLine {
                                client_id,
                                line: bad.to_string(),
                            });
                        }
                        Ok(BoundedLine::Line(line)) => {
                            if reader_tx
                                .send(BrokerEvent::ClientLine { client_id, line })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                let _ = reader_tx.send(BrokerEvent::ClientDisconnected(client_id));
            });
        }
    })
}

/// Runs the broker event loop over arbitrary agent streams and a bound socket.
#[allow(clippy::too_many_arguments)]
pub fn run_broker_on_streams<R, W>(
    mut agent_in: R,
    mut agent_out: W,
    listener: UnixListener,
    socket_path: PathBuf,
    mut event_log: EventLog,
    masker: Arc<SecretMasker>,
    backmux_bin: &str,
    broker_id: &str,
    cwd: &str,
    external_tx: Option<Sender<Sender<BrokerEvent>>>,
) -> Result<(), AcpError>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    let _cleanup = SocketCleanup(socket_path.clone());
    let hs = run_initial_handshake(
        &mut agent_in,
        &mut agent_out,
        &mut event_log,
        &masker,
        backmux_bin,
        broker_id,
        cwd,
    )?;

    let (tx, rx) = mpsc::channel::<BrokerEvent>();
    if let Some(ready_tx) = external_tx {
        let _ = ready_tx.send(tx.clone());
    }

    let stopping = Arc::new(AtomicBool::new(false));
    let accept_thread = spawn_accept_loop(listener, tx.clone(), Arc::clone(&stopping));

    let agent_tx = tx.clone();
    let agent_masker = Arc::clone(&masker);
    let agent_thread = thread::spawn(move || {
        let mut reader = agent_in;
        loop {
            match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES) {
                Ok(BoundedLine::Eof) | Err(_) => break,
                Ok(BoundedLine::Oversized | BoundedLine::InvalidUtf8) => continue,
                Ok(BoundedLine::Line(line)) => {
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    let masked = mask_agent_line(trimmed, &agent_masker);
                    if agent_tx.send(BrokerEvent::AgentLine(masked)).is_err() {
                        break;
                    }
                }
            }
        }
        let _ = agent_tx.send(BrokerEvent::AgentEof);
    });

    let mut state = BrokerState::new(
        agent_out,
        event_log,
        hs.init_result,
        hs.protocol_version,
        hs.session_id,
        hs.session_result,
        hs.next_agent_req_id,
    );

    let mut run_res = Ok(());
    for event in rx {
        match event {
            BrokerEvent::AgentLine(line) => {
                if let Err(e) = state.handle_agent_line(&line) {
                    run_res = Err(e);
                    break;
                }
            }
            BrokerEvent::AgentEof | BrokerEvent::Shutdown => break,
            BrokerEvent::ClientConnected { client_id, writer } => {
                state.handle_client_connected(client_id, writer);
            }
            BrokerEvent::ClientLine { client_id, line } => {
                if let Err(e) = state.handle_client_line(client_id, &line) {
                    run_res = Err(e);
                    break;
                }
            }
            BrokerEvent::ClientDisconnected(client_id) => {
                state.handle_client_disconnected(client_id);
            }
        }
    }

    stopping.store(true, Ordering::SeqCst);
    drop(state);
    let _ = connect_unix_socket(&socket_path);
    let _ = accept_thread.join();
    if agent_thread.is_finished() {
        let _ = agent_thread.join();
    }
    run_res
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
    backmux_bin: String,
    broker_id: String,
    cwd: String,
) -> Result<BrokerHandle, AcpError>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
{
    let listener = bind_unix_socket(&socket_path)?;
    let event_log = EventLog::open(&event_log_path, Arc::clone(&masker))?;
    let (ready_tx, ready_rx) = mpsc::channel();
    let sp = socket_path.clone();
    let join_handle = thread::spawn(move || {
        run_broker_on_streams(
            agent_in,
            agent_out,
            listener,
            sp,
            event_log,
            masker,
            &backmux_bin,
            &broker_id,
            &cwd,
            Some(ready_tx),
        )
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

/// Spawns a harness child (local or `--host`), opens the masked `0600` event
/// log, binds `<store_dir>/console/<id>.acp.sock`, and serves clients until
/// the harness exits.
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
    let (argv, env_pairs) = resolve_target(&broker_cfg, vault)?;
    let masker = match vault {
        Some(v) => Arc::new(
            v.masker()
                .map_err(|e| AcpError::Protocol(e.to_string()))?,
        ),
        None => Arc::new(
            SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>())
                .map_err(|e| AcpError::Protocol(e.to_string()))?,
        ),
    };

    let mut cmd = if let Some(host) = &config.host {
        validate_remote_env(&env_pairs)?;
        let remote_harness = if config.command.is_empty() {
            config.harness.as_deref()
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

    let listener = bind_unix_socket(&sock_path)?;
    let event_log = EventLog::open(&log_path, Arc::clone(&masker))?;

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AcpError::Io(format!("failed to spawn ACP target: {e}")))?;

    let mut agent_stdin = child
        .stdin
        .take()
        .ok_or_else(|| AcpError::Io("agent stdin unavailable".to_string()))?;
    if config.host.is_some() && !env_pairs.is_empty() {
        write_remote_env_preamble(&mut agent_stdin, &env_pairs)?;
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

    let res = run_broker_on_streams(
        BufReader::new(agent_stdout),
        agent_stdin,
        listener,
        sock_path,
        event_log,
        masker,
        &config.backmux_bin,
        &config.id,
        &effective_cwd,
        None,
    );

    let exit_code = wait_or_kill_child(&mut child, Duration::from_secs(2));
    let _ = stderr_thread.join();
    res?;
    exit_code
}
