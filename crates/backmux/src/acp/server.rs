//! Durable headless ACP broker server (`backmux acp _serve`).
//!
//! Owns one harness child process (local or `--host`), starts accepting client
//! connections on `<store>/console/<id>.acp.sock` before running the agent
//! `initialize` handshake (so `_backmux/ping` and `_backmux/msg` are answered
//! immediately while the agent starts), confirms every agent stdin write before
//! marking messages delivered, persists a masked `0600` event log in segments
//! `<store>/logs/<id>.acp.<N>`, and serves 1 controller + N read-only observers.

pub(crate) mod mcp;
pub use mcp::status as session_mcp_status;

use std::fs;
use std::io::{self, BufRead, BufReader};
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use serde_json::json;

use crate::acp::agent_writer::{AgentStdinWrite, AgentWriterHandle};
use crate::acp::masking::Output;
use crate::acp::client::AcpError;
use crate::acp::event_log::EventLog;
use crate::acp::msgs_log::load_msgs_index;
use crate::acp::policy::BrokerPolicy;
use crate::acp::queue::{now_ms, queue_path};
use crate::acp::queue_watch::QueueWatcher;
use crate::acp::server_client::{flush_and_join_all, ClientWriter, CLIENT_WRITE_TIMEOUT};
use crate::acp::server_handshake::{run_initial_handshake, HandshakeResult};
use crate::acp::server_pre_init::{handle_pre_init_client_line, PreInitState};
pub use crate::acp::server_spawn::{run_acp_server, AcpServerConfig};
pub use crate::acp::server_streams::{
    spawn_broker_on_streams, spawn_broker_on_streams_ex, spawn_broker_on_streams_with_policy,
    BrokerHandle,
};
use crate::acp::server_policy::BrokerPolicyOpts;
use crate::acp::server_signal::StopPipe;
use crate::acp::server_state::{BrokerState, ClientId};
use crate::vault::mask::SecretMasker;
use crate::{read_bounded_line_recovering, BoundedLine, MAX_LINE_BYTES};

/// Internal events delivered to the single-threaded broker coordinator loop.
pub enum BrokerEvent {
    HandshakeReady,
    HandshakeFailed(AcpError),
    AgentLine(String),
    AgentWriteDone {
        write_id: u64,
        ok: bool,
    },
    AgentEof,
    QueueTick,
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

struct SocketCleanup(PathBuf);

impl Drop for SocketCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn spawn_accept_loop(
    listener: UnixListener,
    stop_r: libc::c_int,
    tx: Sender<BrokerEvent>,
    stopping: Arc<AtomicBool>,
    max_client_queue_bytes: usize,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let _ = listener.set_nonblocking(true);
        let lfd = listener.as_raw_fd();
        let mut next_client_id: ClientId = 1;
        let mut pfds = [
            libc::pollfd { fd: lfd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: stop_r, events: libc::POLLIN, revents: 0 },
        ];
        'outer: loop {
            if stopping.load(Ordering::SeqCst) {
                break;
            }
            pfds[0].revents = 0;
            pfds[1].revents = 0;
            let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
            if rc < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if pfds[1].revents != 0 || stopping.load(Ordering::SeqCst) {
                break;
            }
            if (pfds[0].revents & libc::POLLIN) == 0 {
                continue;
            }
            loop {
                if stopping.load(Ordering::SeqCst) {
                    break 'outer;
                }
                let stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    // A client that hung up before its accept: skip it.
                    Err(e) if matches!(e.raw_os_error(), Some(libc::ECONNABORTED | libc::EPROTO)) => continue,
                    Err(_) => {
                        // Out of descriptors or memory. The system gives no
                        // event when one is freed, so wait 100 ms (or for a
                        // stop) before accepting again.
                        pfds[1].revents = 0;
                        if unsafe { libc::poll(&mut pfds[1], 1, 100) } > 0 {
                            break 'outer;
                        }
                        break;
                    }
                };
                let _ = stream.set_nonblocking(false);
                let Ok(write_stream) = stream.try_clone() else { continue };
                let Ok(writer) = ClientWriter::spawn(write_stream, max_client_queue_bytes) else { continue };
                let client_queue = writer.queue.clone();
                let client_id = next_client_id;
                next_client_id += 1;

                if tx.send(BrokerEvent::ClientConnected { client_id, writer }).is_err() {
                    break 'outer;
                }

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
                                let _ = client_queue.try_push(bad.to_string());
                            }
                            Ok(BoundedLine::Line(line)) => {
                                if reader_tx.send(BrokerEvent::ClientLine { client_id, line }).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    let _ = reader_tx.send(BrokerEvent::ClientDisconnected(client_id));
                });
            }
        }
        unsafe { libc::close(stop_r); }
    })
}

pub type AgentExitCallback = Box<dyn FnOnce() -> (Option<i32>, Option<i32>) + Send>;

/// Optional parameters for `run_broker_on_streams`.
pub struct BrokerStreamOptions {
    pub backmux_bin: Option<String>,
    pub host: Option<String>,
    pub store_dir: PathBuf,
    pub broker_id: String,
    pub cwd: String,
    pub role: Option<String>,
    pub operator_location: String,
    pub system_prompt: Option<String>,
    pub max_client_queue_bytes: usize,
    pub ready_tx: Option<Sender<Sender<BrokerEvent>>>,
    pub notify_ready_before_handshake: bool,
    pub on_agent_eof: Option<AgentExitCallback>,
    pub policy: BrokerPolicy,
    pub home_dir: PathBuf,
    pub shared_policy: Option<Arc<Mutex<BrokerPolicy>>>,
    pub on_handshake_failed: Option<Box<dyn FnOnce() -> Option<String> + Send>>,
}

type HandshakePayload<R, W> = (HandshakeResult, EventLog, R, W);

/// Runs the broker event loop over arbitrary agent streams and a bound socket.
pub fn run_broker_on_streams<R, W>(
    agent_in: R,
    agent_out: W,
    listener: UnixListener,
    socket_path: PathBuf,
    event_log: EventLog,
    masker: Arc<SecretMasker>,
    opts: BrokerStreamOptions,
) -> Result<(), AcpError>
where
    R: BufRead + Send + 'static,
    W: AgentStdinWrite,
{
    run_with_startup(agent_in, agent_out, (listener, socket_path), event_log, masker, opts, Startup::default())
}

#[derive(Default)]
pub(super) struct Startup {
    pub gateway: Option<crate::bmux::gateway::monitor::Monitor>,
    pub login: Option<String>,
    pub provider: Option<super::provider_setup::Setup>,
}

pub(super) fn run_with_startup<R, W>(
    mut agent_in: R,
    mut agent_out: W,
    socket: (UnixListener, PathBuf),
    mut event_log: EventLog,
    masker: Arc<SecretMasker>,
    mut opts: BrokerStreamOptions,
    startup: Startup,
) -> Result<(), AcpError>
where
    R: BufRead + Send + 'static,
    W: AgentStdinWrite,
{
    let (listener, socket_path) = socket;
    let _cleanup = SocketCleanup(socket_path);
    let (tx, rx) = mpsc::channel::<BrokerEvent>();
    let stopping = Arc::new(AtomicBool::new(false));
    let (stop_r, mut stop_pipe) = StopPipe::new()
        .map_err(|e| AcpError::Io(format!("failed to create broker stop pipe: {e}")))?;

    // Start accepting clients BEFORE running the agent initialize handshake so
    // `_backmux/ping` and `_backmux/msg` never stall or time out on slow startup.
    let accept_thread = spawn_accept_loop(listener, stop_r, tx.clone(), Arc::clone(&stopping), opts.max_client_queue_bytes);
    if opts.notify_ready_before_handshake {
        if let Some(ready_tx) = opts.ready_tx.take() {
            let _ = ready_tx.send(tx.clone());
        }
    }

    let hs_slot: Arc<Mutex<Option<HandshakePayload<R, W>>>> = Arc::new(Mutex::new(None));
    let hs_slot_bg = Arc::clone(&hs_slot);
    let hs_tx = tx.clone();
    let hs_masker = Arc::clone(&masker);
    let hs_bin = opts.backmux_bin.clone();
    let hs_host = opts.host.clone();
    let hs_id = opts.broker_id.clone();
    let hs_cwd = opts.cwd.clone();
    let hs_role = opts.role.clone();
    let hs_prompt = opts.system_prompt.clone();
    let handshake_thread = thread::spawn(move || {
        match run_initial_handshake(
            &mut agent_in,
            &mut agent_out,
            &mut event_log,
            &hs_masker,
            hs_bin.as_deref(),
            hs_host.as_deref(),
            &hs_id,
            &hs_cwd,
            hs_prompt.as_deref(),
            hs_role.as_deref(),
            startup.login.as_deref(),
            startup.provider.as_ref(),
        ) {
            Ok(hs) => {
                *hs_slot_bg.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((hs, event_log, agent_in, agent_out));
                let _ = hs_tx.send(BrokerEvent::HandshakeReady);
            }
            Err(e) => {
                let _ = hs_tx.send(BrokerEvent::HandshakeFailed(e));
            }
        }
    });

    // Scan `.msgs` ONCE at broker startup to populate delivered keys and IDs in memory.
    let mut msgs_index = load_msgs_index(&opts.store_dir, &opts.broker_id, now_ms() / 1000);
    super::receipt_recovery::recover(&opts.store_dir, &opts.broker_id, &mut msgs_index);

    // Phase 1: service `_backmux/ping` and `_backmux/msg` while initializing.
    let mut pre = PreInitState::new(msgs_index.delivered_keys, msgs_index.delivered_ids);
    pre.mcp.remote = opts.host.is_some();
    let mut init_res: Option<Result<(), AcpError>> = None;

    for event in &rx {
        match event {
            BrokerEvent::HandshakeReady => {
                init_res = Some(Ok(()));
                break;
            }
            BrokerEvent::HandshakeFailed(e) => {
                init_res = Some(Err(e));
                break;
            }
            BrokerEvent::Shutdown => {
                init_res = None;
                break;
            }
            BrokerEvent::ClientConnected { client_id, writer } => {
                pre.clients.insert(client_id, writer);
            }
            BrokerEvent::ClientDisconnected(cid) => {
                pre.remove_client(cid);
                if pre.shutdown_requested {
                    init_res = None;
                    break;
                }
            }
            BrokerEvent::ClientLine { client_id, line } => {
                handle_pre_init_client_line(&opts.store_dir, &opts.broker_id, &mut pre, client_id, line);
                if pre.shutdown_requested {
                    init_res = None;
                    break;
                }
            }
            BrokerEvent::AgentLine(_)
            | BrokerEvent::AgentWriteDone { .. }
            | BrokerEvent::AgentEof
            | BrokerEvent::QueueTick => {}
        }
    }

    let payload = match init_res {
        Some(Ok(())) => hs_slot.lock().unwrap_or_else(|e| e.into_inner()).take(),
        Some(Err(e)) => {
            let stderr_tail = opts.on_handshake_failed.take().and_then(|f| f());
            let detail = match stderr_tail.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(tail) => format!("{e}: {tail}"),
                None => e.to_string(),
            };
            eprintln!("backmux: {detail}");
            let notice = json!({
                "jsonrpc": "2.0",
                "method": "_backmux/event",
                "params": {
                    "replayed": false,
                    "event": {
                        "type": "startup_failed",
                        "message": detail,
                    }
                }
            })
            .to_string();
            for w in pre.clients.values() {
                let _ = w.try_push(notice.clone());
            }
            stopping.store(true, Ordering::SeqCst);
            pre.fail_startup(&e);
            flush_and_join_all(pre.clients.into_values().collect(), CLIENT_WRITE_TIMEOUT);
            stop_pipe.signal();
            let _ = accept_thread.join();
            let _ = handshake_thread.join();
            return Err(e);
        }
        None => {
            stopping.store(true, Ordering::SeqCst);
            flush_and_join_all(pre.clients.into_values().collect(), CLIENT_WRITE_TIMEOUT);
            stop_pipe.signal();
            let _ = accept_thread.join();
            return Ok(());
        }
    };
    let _ = handshake_thread.join();
    let Some((hs, event_log, agent_in, agent_out)) = payload else {
        return Err(AcpError::Protocol("ACP handshake payload missing".into()));
    };

    // Phase 2: agent initialized; spawn bounded non-blocking stdin writer,
    // stdout reader, and event-driven queue watcher.
    let (agent_write_tx, agent_writer) = AgentWriterHandle::spawn(agent_out, tx.clone());

    let agent_tx = tx.clone();
    let mut output = Output::new(masker);
    let agent_thread = thread::spawn(move || {
        let mut reader = agent_in;
        loop {
            match read_bounded_line_recovering(&mut reader, MAX_LINE_BYTES) {
                Ok(BoundedLine::Eof) | Err(_) => break,
                Ok(BoundedLine::Oversized | BoundedLine::InvalidUtf8) => continue,
                Ok(BoundedLine::Line(line)) => {
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    for masked in output.lines(trimmed) {
                        if agent_tx.send(BrokerEvent::AgentLine(masked)).is_err() {
                            return;
                        }
                    }
                }
            }
        }
        for tail in output.finish() {
            if agent_tx.send(BrokerEvent::AgentLine(tail.to_string())).is_err() {
                return;
            }
        }
        let _ = agent_tx.send(BrokerEvent::AgentEof);
    });

    let queue_watcher = match queue_path(&opts.store_dir, &opts.broker_id) {
        Ok(qp) => match QueueWatcher::spawn(qp, tx.clone()) {
            Ok(w) => Some(w),
            Err(e) => {
                eprintln!("backmux: warning: failed to start ACP queue watcher: {e}");
                None
            }
        },
        Err(e) => {
            eprintln!("backmux: warning: failed to resolve ACP queue path for watcher: {e}");
            None
        }
    };

    let mut state = BrokerState::new(
        agent_write_tx,
        event_log,
        hs.init_result,
        hs.protocol_version,
        hs.session_id,
        hs.session_result,
        hs.next_agent_req_id,
        opts.store_dir,
        opts.broker_id,
        hs.has_backmux_mcp,
        opts.cwd.clone(),
        hs.mcp_servers,
        pre.msg_sent_at,
        pre.warned_malformed,
        pre.delivered_keys,
        pre.delivered_ids,
        BrokerPolicyOpts {
            policy: opts.policy,
            home_dir: opts.home_dir,
            shared_policy: opts.shared_policy,
        },
    );
    state.gateway = startup.gateway;
    state.mcp = pre.mcp;
    if let Some(snapshot) = hs.state {
        state.observe_foreground(&snapshot);
    }
    state.configure_operator(opts.role, opts.operator_location, hs.is_new_session);
    state.system_prompt = opts.system_prompt;
    state.owner_client_id = pre.owner_client_id;
    state.owner_claimed = pre.owner_claimed;
    for (cid, writer) in pre.clients {
        state.handle_client_connected(cid, writer);
    }
    if let Some(ready_tx) = opts.ready_tx.take() {
        let _ = ready_tx.send(tx.clone());
    }

    let mut run_res = Ok(());
    for (cid, line) in pre.deferred {
        if let Err(e) = state.handle_client_line(cid, &line) {
            run_res = Err(e);
            break;
        }
        if state.shutdown_requested {
            break;
        }
    }
    if run_res.is_ok() && !state.shutdown_requested {
        state.try_start_next_drain();
    }

    let mut agent_exited = false;
    if run_res.is_ok() && !state.shutdown_requested {
        for event in rx {
            match event {
                BrokerEvent::AgentLine(line) => {
                    if let Err(e) = state.handle_agent_line(&line) {
                        run_res = Err(e);
                        break;
                    }
                }
                BrokerEvent::AgentWriteDone { write_id, ok } => {
                    state.handle_agent_write_done(write_id, ok);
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
                BrokerEvent::QueueTick => state.handle_queue_tick(),
                BrokerEvent::Shutdown => break,
                BrokerEvent::ClientConnected { client_id, writer } => {
                    state.handle_client_connected(client_id, writer);
                }
                BrokerEvent::ClientLine { client_id, line } => {
                    if let Err(e) = state.handle_client_line(client_id, &line) {
                        run_res = Err(e);
                        break;
                    }
                    if state.shutdown_requested {
                        break;
                    }
                }
                BrokerEvent::ClientDisconnected(client_id) => {
                    state.handle_client_disconnected(client_id);
                    if state.shutdown_requested {
                        break;
                    }
                }
                BrokerEvent::HandshakeReady | BrokerEvent::HandshakeFailed(_) => {}
            }
        }
    }

    stopping.store(true, Ordering::SeqCst);
    if !agent_exited {
        state.flush_and_join_clients();
    }
    drop(state);
    stop_pipe.signal();
    let _ = accept_thread.join();
    if let Some(wt) = queue_watcher {
        wt.stop_and_join();
    }
    agent_writer.stop_and_join();
    if agent_thread.is_finished() {
        let _ = agent_thread.join();
    }
    run_res
}
