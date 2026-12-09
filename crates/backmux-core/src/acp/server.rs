//! Durable headless ACP broker server (`backmux acp _serve`).
//!
//! Owns one harness child process (local or `--host`), runs `initialize` and
//! session start/recovery once with `backmux mcp --session <id>` injected via
//! `resolve_backmux_bin`, persists a masked `0600` event log in segments
//! `<store>/logs/<id>.acp.<N>` (one per agent session), and serves
//! 1 controller + N read-only observers over `<store>/console/<id>.acp.sock`.
//! While it runs, the broker holds an exclusive lock on
//! `<store>/console/<id>.acp.lock`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use serde_json::json;

use crate::acp::broker::mask_agent_line;
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::server_client::{ClientWriter, MAX_CLIENT_QUEUE_BYTES};
use crate::acp::server_handshake::run_initial_handshake;
pub use crate::acp::server_spawn::{run_acp_server, AcpServerConfig};
use crate::acp::server_state::{BrokerState, ClientId};
use crate::acp::sock::{bind_unix_socket, connect_unix_socket, lock_broker};
use crate::vault::mask::SecretMasker;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

/// Internal events delivered to the single-threaded broker coordinator loop.
pub enum BrokerEvent {
    AgentLine(String),
    AgentEof,
    ClientConnected {
        client_id: ClientId,
        writer: ClientWriter,
    },
    ClientLine {
        client_id: ClientId,
        line: String,
    },
    ClientDisconnected(ClientId),
    Shutdown,
}

/// Handle for a background broker started by `spawn_broker_on_streams`.
/// `event_log_path` is the log's base path; segments are `<base>.<N>`.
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
    max_client_queue_bytes: usize,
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
            let Ok(write_stream) = stream.try_clone() else {
                continue;
            };
            let Ok(writer) = ClientWriter::spawn(write_stream, max_client_queue_bytes) else {
                continue;
            };
            let client_queue = writer.queue.clone();
            let client_id = next_client_id;
            next_client_id += 1;

            if tx
                .send(BrokerEvent::ClientConnected { client_id, writer })
                .is_err()
            {
                break;
            }

            let reader_tx = tx.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream);
                loop {
                    match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES) {
                        Ok(BoundedLine::Eof) | Err(_) => break,
                        Ok(BoundedLine::Oversized | BoundedLine::InvalidUtf8) => {
                            // Send -32700 directly to the client writer and discard the line.
                            let bad = json!({
                                "jsonrpc": "2.0",
                                "id": null,
                                "error": {
                                    "code": -32700,
                                    "message": "parse error: oversized or invalid UTF-8 JSON-RPC line"
                                }
                            });
                            let _ = client_queue.try_push(bad.to_string());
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

pub type AgentExitCallback = Box<dyn FnOnce() -> (Option<i32>, Option<i32>) + Send>;

/// Optional parameters for `run_broker_on_streams`.
pub struct BrokerStreamOptions {
    pub backmux_bin: Option<String>,
    pub host: Option<String>,
    pub broker_id: String,
    pub cwd: String,
    pub max_client_queue_bytes: usize,
    pub ready_tx: Option<Sender<Sender<BrokerEvent>>>,
    pub on_agent_eof: Option<AgentExitCallback>,
}

/// Runs the broker event loop over arbitrary agent streams and a bound socket.
pub fn run_broker_on_streams<R, W>(
    mut agent_in: R,
    mut agent_out: W,
    listener: UnixListener,
    socket_path: PathBuf,
    mut event_log: EventLog,
    masker: Arc<SecretMasker>,
    mut opts: BrokerStreamOptions,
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
        opts.backmux_bin.as_deref(),
        opts.host.as_deref(),
        &opts.broker_id,
        &opts.cwd,
    )?;

    let (tx, rx) = mpsc::channel::<BrokerEvent>();
    if let Some(ready_tx) = opts.ready_tx.take() {
        let _ = ready_tx.send(tx.clone());
    }

    // Offload agent stdin writes so the coordinator never blocks on a slow agent.
    let (agent_write_tx, agent_write_rx) = mpsc::channel::<String>();
    let agent_writer_thread = thread::spawn(move || {
        for line in agent_write_rx {
            if agent_out
                .write_all(line.as_bytes())
                .and_then(|_| agent_out.write_all(b"\n"))
                .and_then(|_| agent_out.flush())
                .is_err()
            {
                break;
            }
        }
    });

    let stopping = Arc::new(AtomicBool::new(false));
    let accept_thread = spawn_accept_loop(
        listener,
        tx.clone(),
        Arc::clone(&stopping),
        opts.max_client_queue_bytes,
    );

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
        agent_write_tx,
        event_log,
        hs.init_result,
        hs.protocol_version,
        hs.session_id,
        hs.session_result,
        hs.next_agent_req_id,
    );

    let mut run_res = Ok(());
    let mut agent_exited = false;
    for event in rx {
        match event {
            BrokerEvent::AgentLine(line) => {
                if let Err(e) = state.handle_agent_line(&line) {
                    run_res = Err(e);
                    break;
                }
            }
            BrokerEvent::AgentEof => {
                agent_exited = true;
                let (code, signal) = opts
                    .on_agent_eof
                    .take()
                    .map(|f| f())
                    .unwrap_or((Some(0), None));
                state.handle_agent_exited(code, signal);
                break;
            }
            BrokerEvent::Shutdown => break,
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
    if !agent_exited {
        state.flush_and_join_clients();
    }
    drop(state);
    let _ = connect_unix_socket(&socket_path);
    let _ = accept_thread.join();
    let _ = agent_writer_thread.join();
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
    backmux_bin: Option<String>,
    broker_id: String,
    cwd: String,
) -> Result<BrokerHandle, AcpError>
where
    R: BufRead + Send + 'static,
    W: Write + Send + 'static,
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
    let opts = BrokerStreamOptions {
        backmux_bin,
        host: None,
        broker_id,
        cwd,
        max_client_queue_bytes: MAX_CLIENT_QUEUE_BYTES,
        ready_tx: Some(ready_tx),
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
