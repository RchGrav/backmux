//! Local loopback TCP listener (`127.0.0.1:P` / `[::1]:P`) and channel
//! multiplexer for forwarding OAuth callback traffic over a pluggable sink.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::os::unix::io::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::util::cancel::CancelPipe;
use crate::oauth::OAuthError;

/// Maximum read/write chunk size per tunnel frame (64 KiB).
pub const MAX_CHUNK_SIZE: usize = 64 * 1024;
/// Maximum concurrent loopback connections (matches `SHIM_TUNNEL_MAX`).
pub const MAX_CONNS: usize = 32;
/// Bounded per-connection write queue capacity (64 frames * 64 KiB <= 4 MiB).
const WRITE_QUEUE_CAP: usize = 64;

const READ_TIMEOUT: Duration = Duration::from_millis(50);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Pluggable transport sink notified when local loopback connections open,
/// send data, or close (maps to `SHIM_TCP_OPEN` / `SHIM_TCP_DATA` / `SHIM_TCP_CLOSE`).
pub trait TunnelSink: Send + Sync {
    fn on_open(&self, conn_id: u32, port: u16);
    fn on_data(&self, conn_id: u32, data: &[u8]);
    fn on_close(&self, conn_id: u32);
    fn on_complete(&self) {}
}

struct ConnHandle {
    stream: TcpStream,
    tx: SyncSender<Vec<u8>>,
    rx_bytes: Arc<AtomicUsize>,
    tx_bytes: Arc<AtomicUsize>,
}

struct TunnelState {
    port: u16,
    next_conn_id: AtomicU32,
    shutdown: AtomicBool,
    completed: AtomicBool,
    deadline: Instant,
    conns: Mutex<HashMap<u32, ConnHandle>>,
    sink: Arc<dyn TunnelSink>,
    wake: Arc<CancelPipe>,
    /// Held while `on_complete` runs and while `shutdown` is set: once `shutdown`
    /// returns, no completion callback runs or starts, so the sink's owner may free it.
    complete_gate: Mutex<()>,
}

impl TunnelState {
    fn is_stopped(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
            || self.completed.load(Ordering::Acquire)
            || Instant::now() >= self.deadline
    }

    fn mark_completed(&self) {
        let _gate = self.complete_gate.lock().unwrap_or_else(|e| e.into_inner());
        if !self.shutdown.load(Ordering::Acquire) && !self.completed.swap(true, Ordering::AcqRel) {
            self.wake.cancel();
            self.sink.on_complete();
        }
    }

    fn alloc_conn_id(&self) -> u32 {
        loop {
            let id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                return id;
            }
        }
    }

    fn remove_and_shutdown(&self, conn_id: u32) -> Option<(usize, usize)> {
        let removed = {
            let mut map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&conn_id)
        };
        if let Some(handle) = removed {
            let _ = handle.stream.shutdown(Shutdown::Both);
            drop(handle.tx);
            Some((
                handle.rx_bytes.load(Ordering::Acquire),
                handle.tx_bytes.load(Ordering::Acquire),
            ))
        } else {
            None
        }
    }

    fn close_all(&self) {
        let drained: Vec<(u32, ConnHandle)> = {
            let mut map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().collect()
        };
        for (conn_id, handle) in drained {
            let _ = handle.stream.shutdown(Shutdown::Both);
            drop(handle.tx);
            self.sink.on_close(conn_id);
        }
    }
}

/// Active loopback TCP listener that multiplexes local connections onto a
/// `TunnelSink` until the first callback completes, stopped, or timed out.
pub struct TunnelListener {
    state: Arc<TunnelState>,
    accept_thread: Mutex<Option<JoinHandle<()>>>,
}

impl TunnelListener {
    /// Binds the loopback address matching `redirect_host` (`[::1]` for IPv6
    /// loopback, `127.0.0.1` for IPv4, and both when available for `localhost`)
    /// and starts accepting connections in a background thread.
    pub fn bind(
        redirect_host: &str,
        port: u16,
        sink: Arc<dyn TunnelSink>,
        timeout: Duration,
    ) -> Result<Self, OAuthError> {
        let primary_addr = if redirect_host == "[::1]" {
            format!("[::1]:{port}")
        } else {
            format!("127.0.0.1:{port}")
        };
        let primary = TcpListener::bind(&primary_addr).map_err(|e| {
            OAuthError::BindFailed(format!("failed to bind {primary_addr}: {e}"))
        })?;
        Self::start_listeners(primary, redirect_host.eq_ignore_ascii_case("localhost"), sink, timeout)
    }

    /// Starts a `TunnelListener` from an already-bound `TcpListener` (used in
    /// tests to avoid bind-drop-rebind port races under parallel test load).
    #[cfg(test)]
    pub(crate) fn from_listener(
        primary: TcpListener,
        sink: Arc<dyn TunnelSink>,
        timeout: Duration,
    ) -> Result<Self, OAuthError> {
        Self::start_listeners(primary, false, sink, timeout)
    }

    fn start_listeners(
        primary: TcpListener,
        also_bind_v6: bool,
        sink: Arc<dyn TunnelSink>,
        timeout: Duration,
    ) -> Result<Self, OAuthError> {
        let mut listeners = Vec::new();
        let actual_port = primary
            .local_addr()
            .map_err(|e| {
                OAuthError::BindFailed(format!("failed to inspect local address: {e}"))
            })?
            .port();
        primary.set_nonblocking(true).map_err(|e| {
            OAuthError::BindFailed(format!("failed to configure non-blocking listener: {e}"))
        })?;
        listeners.push(primary);

        if also_bind_v6 {
            if let Ok(v6) = TcpListener::bind(format!("[::1]:{actual_port}")) {
                if v6.set_nonblocking(true).is_ok() {
                    listeners.push(v6);
                }
            }
        }

        let state = Arc::new(TunnelState {
            port: actual_port,
            next_conn_id: AtomicU32::new(1),
            shutdown: AtomicBool::new(false),
            completed: AtomicBool::new(false),
            deadline: Instant::now() + timeout,
            conns: Mutex::new(HashMap::new()),
            complete_gate: Mutex::new(()),
            wake: CancelPipe::new_or_unarmed(),
            sink,
        });

        let thread_state = Arc::clone(&state);
        let handle = thread::Builder::new()
            .name(format!("bm-oauth-{actual_port}"))
            .spawn(move || accept_loop(listeners, thread_state))
            .map_err(|e| OAuthError::Io(format!("failed to spawn accept thread: {e}")))?;

        Ok(Self {
            state,
            accept_thread: Mutex::new(Some(handle)),
        })
    }

    pub fn port(&self) -> u16 {
        self.state.port
    }

    pub fn is_expired(&self) -> bool {
        self.state.completed.load(Ordering::Acquire) || Instant::now() >= self.state.deadline
    }

    pub fn remaining_ms(&self) -> u64 {
        if self.state.completed.load(Ordering::Acquire) {
            return 0;
        }
        let now = Instant::now();
        if now >= self.state.deadline {
            return 0;
        }
        let rem = self.state.deadline.saturating_duration_since(now);
        let ms = rem.as_nanos().div_ceil(1_000_000);
        ms.clamp(1, i32::MAX as u128) as u64
    }

    /// Enqueues remote response bytes (`SHIM_TCP_DATA`) onto the connection's
    /// bounded non-blocking writer channel so a stalled local client never
    /// blocks the caller's poll loop.
    pub fn send_data(&self, conn_id: u32, data: &[u8]) -> Result<(), OAuthError> {
        if self.state.shutdown.load(Ordering::Acquire) {
            return Err(OAuthError::Closed);
        }
        let tx = {
            let map = self.state.conns.lock().unwrap_or_else(|e| e.into_inner());
            let Some(h) = map.get(&conn_id) else {
                return Err(OAuthError::Closed);
            };
            h.tx.clone()
        };
        for chunk in data.chunks(MAX_CHUNK_SIZE) {
            match tx.try_send(chunk.to_vec()) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    return Err(OAuthError::Io(format!(
                        "write queue full for conn {conn_id}"
                    )));
                }
                Err(TrySendError::Disconnected(_)) => {
                    return Err(OAuthError::Closed);
                }
            }
        }
        Ok(())
    }

    /// Closes a local loopback connection in response to remote `SHIM_TCP_CLOSE`.
    /// Drops the writer channel so `write_loop` flushes any queued response
    /// bytes before shutting down the socket.
    pub fn close_conn(&self, conn_id: u32) {
        let removed = {
            let mut map = self.state.conns.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&conn_id)
        };
        if let Some(handle) = removed {
            drop(handle.tx);
            if handle.rx_bytes.load(Ordering::Acquire) > 0
                && handle.tx_bytes.load(Ordering::Acquire) > 0
            {
                self.state.mark_completed();
            }
        }
    }

    /// Stops accepting new connections, closes all active channels, and joins
    /// the accept thread.
    pub fn shutdown(&self) {
        {
            let _gate = self.state.complete_gate.lock().unwrap_or_else(|e| e.into_inner());
            self.state.shutdown.store(true, Ordering::Release);
            self.state.wake.cancel();
        }
        self.state.close_all();
        if let Some(handle) = self
            .accept_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = handle.join();
        }
    }
}

impl Drop for TunnelListener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// On native Linux, verifies that a loopback TCP peer belongs to the current
/// effective UID by matching the peer's source port in `/proc/net/tcp` or
/// `/proc/net/tcp6`. On WSL, the browser runs on the Windows host (relayed as
/// UID 0 in NAT mode, or absent from Linux `/proc/net/tcp` in mirrored mode),
/// so the UID check is skipped just as on macOS.
#[cfg(target_os = "linux")]
fn verify_loopback_peer_uid(peer: SocketAddr) -> bool {
    if crate::vault::machine_id::is_wsl() {
        return true;
    }
    let my_uid = unsafe { libc::geteuid() } as u32;
    let (path, want_addr) = match peer {
        SocketAddr::V4(v4) => ("/proc/net/tcp", format!("0100007F:{:04X}", v4.port())),
        SocketAddr::V6(v6) => (
            "/proc/net/tcp6",
            format!("00000000000000000000000001000000:{:04X}", v6.port()),
        ),
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return false;
    };
    for line in contents.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 8 {
            continue;
        }
        // Field 1 is local_address (client's loopback IP:port), field 7 is uid.
        if fields[1].eq_ignore_ascii_case(&want_addr) {
            if let Ok(uid) = fields[7].parse::<u32>() {
                if uid == my_uid {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(not(target_os = "linux"))]
fn verify_loopback_peer_uid(_peer: SocketAddr) -> bool {
    true
}

fn reap_finished(workers: &mut Vec<JoinHandle<()>>) {
    let mut i = 0;
    while i < workers.len() {
        if workers[i].is_finished() {
            let h = workers.swap_remove(i);
            let _ = h.join();
        } else {
            i += 1;
        }
    }
}

fn accept_loop(listeners: Vec<TcpListener>, state: Arc<TunnelState>) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let mut pfds = Vec::with_capacity(listeners.len() + 1);

    while !state.is_stopped() {
        for listener in &listeners {
            loop {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        if !verify_loopback_peer_uid(peer) {
                            let _ = stream.shutdown(Shutdown::Both);
                            continue;
                        }
                        reap_finished(&mut workers);
                        let conn_id = state.alloc_conn_id();
                        if let Some(handles) = spawn_connection(conn_id, stream, Arc::clone(&state)) {
                            workers.extend(handles);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
        }
        reap_finished(&mut workers);
        if state.is_stopped() {
            break;
        }
        let now = Instant::now();
        if now >= state.deadline {
            break;
        }
        let rem_ms = state.deadline.saturating_duration_since(now).as_millis();
        pfds.clear();
        for listener in &listeners {
            pfds.push(libc::pollfd {
                fd: listener.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let wake_fd = state.wake.read_fd();
        let timeout_ms = if wake_fd >= 0 {
            pfds.push(libc::pollfd {
                fd: wake_fd,
                events: libc::POLLIN,
                revents: 0,
            });
            rem_ms.clamp(1, i32::MAX as u128) as libc::c_int
        } else {
            // Fallback cap only when EMFILE prevented creating the shutdown wake pipe.
            rem_ms.clamp(1, 20) as libc::c_int
        };
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms) };
        if rc < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }

    state.close_all();
    for handle in workers {
        let _ = handle.join();
    }
}

fn spawn_connection(
    conn_id: u32,
    stream: TcpStream,
    state: Arc<TunnelState>,
) -> Option<[JoinHandle<()>; 2]> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_nodelay(true);

    let writer_stream = stream.try_clone().ok()?;
    let shutdown_stream = stream.try_clone().ok()?;
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(WRITE_QUEUE_CAP);
    let rx_bytes = Arc::new(AtomicUsize::new(0));
    let tx_bytes = Arc::new(AtomicUsize::new(0));
    {
        let mut map = state.conns.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_CONNS {
            return None;
        }
        map.insert(
            conn_id,
            ConnHandle {
                stream: shutdown_stream,
                tx,
                rx_bytes: Arc::clone(&rx_bytes),
                tx_bytes: Arc::clone(&tx_bytes),
            },
        );
    }

    let w_state = Arc::clone(&state);
    let w_rx = Arc::clone(&rx_bytes);
    let w_tx = Arc::clone(&tx_bytes);
    let write_handle = match thread::Builder::new()
        .name(format!("bm-oauth-wr-{conn_id}"))
        .spawn(move || write_loop(conn_id, writer_stream, rx, w_rx, w_tx, w_state))
    {
        Ok(h) => h,
        Err(_) => {
            state.remove_and_shutdown(conn_id);
            return None;
        }
    };

    let r_state = Arc::clone(&state);
    match thread::Builder::new()
        .name(format!("bm-oauth-rd-{conn_id}"))
        .spawn(move || read_loop(conn_id, stream, rx_bytes, tx_bytes, r_state))
    {
        Ok(read_handle) => Some([read_handle, write_handle]),
        Err(_) => {
            state.remove_and_shutdown(conn_id);
            let _ = write_handle.join();
            None
        }
    }
}

fn write_loop(
    conn_id: u32,
    mut stream: TcpStream,
    rx: mpsc::Receiver<Vec<u8>>,
    rx_bytes: Arc<AtomicUsize>,
    tx_bytes: Arc<AtomicUsize>,
    state: Arc<TunnelState>,
) {
    while let Ok(chunk) = rx.recv() {
        if stream.write_all(&chunk).is_err() || stream.flush().is_err() {
            if state.remove_and_shutdown(conn_id).is_some() {
                state.sink.on_close(conn_id);
            }
            return;
        }
        tx_bytes.fetch_add(chunk.len(), Ordering::Release);
    }
    let _ = stream.shutdown(Shutdown::Both);
    if rx_bytes.load(Ordering::Acquire) > 0 && tx_bytes.load(Ordering::Acquire) > 0 {
        state.mark_completed();
    }
}

fn read_loop(
    conn_id: u32,
    mut stream: TcpStream,
    rx_bytes: Arc<AtomicUsize>,
    tx_bytes: Arc<AtomicUsize>,
    state: Arc<TunnelState>,
) {
    state.sink.on_open(conn_id, state.port);
    let mut buf = vec![0u8; MAX_CHUNK_SIZE];
    while !state.is_stopped() {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                rx_bytes.fetch_add(n, Ordering::Release);
                state.sink.on_data(conn_id, &buf[..n]);
            }
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    if state.remove_and_shutdown(conn_id).is_some() {
        state.sink.on_close(conn_id);
    }
    if rx_bytes.load(Ordering::Acquire) > 0 && tx_bytes.load(Ordering::Acquire) > 0 {
        state.mark_completed();
    }
}

#[cfg(test)]
#[path = "tunnel_tests.rs"]
mod tests;
