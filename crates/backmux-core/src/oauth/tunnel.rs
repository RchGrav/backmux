//! Local loopback TCP listener (`127.0.0.1:P`) and channel multiplexer for
//! forwarding OAuth callback traffic over a pluggable tunnel sink.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::oauth::OAuthError;

/// Maximum read/write chunk size per tunnel frame (64 KiB).
pub const MAX_CHUNK_SIZE: usize = 64 * 1024;
/// Maximum concurrent loopback connections (matches `SHIM_TUNNEL_MAX`).
pub const MAX_CONNS: usize = 32;

const POLL_INTERVAL: Duration = Duration::from_millis(20);
const READ_TIMEOUT: Duration = Duration::from_millis(50);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// Pluggable transport sink notified when local loopback connections open,
/// send data, or close (maps to `SHIM_TCP_OPEN` / `SHIM_TCP_DATA` / `SHIM_TCP_CLOSE`).
pub trait TunnelSink: Send + Sync {
    fn on_open(&self, conn_id: u32, port: u16);
    fn on_data(&self, conn_id: u32, data: &[u8]);
    fn on_close(&self, conn_id: u32);
}

struct TunnelState {
    port: u16,
    next_conn_id: AtomicU32,
    shutdown: AtomicBool,
    deadline: Instant,
    conns: Mutex<HashMap<u32, TcpStream>>,
    sink: Arc<dyn TunnelSink>,
}

impl TunnelState {
    fn is_stopped(&self) -> bool {
        self.shutdown.load(Ordering::Acquire) || Instant::now() >= self.deadline
    }

    fn alloc_conn_id(&self) -> u32 {
        loop {
            let id = self.next_conn_id.fetch_add(1, Ordering::Relaxed);
            if id != 0 {
                return id;
            }
        }
    }

    fn remove_and_shutdown(&self, conn_id: u32) -> bool {
        let removed = {
            let mut map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(&conn_id)
        };
        if let Some(stream) = removed {
            let _ = stream.shutdown(Shutdown::Both);
            true
        } else {
            false
        }
    }

    fn close_all(&self) {
        let drained: Vec<(u32, TcpStream)> = {
            let mut map = self.conns.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().collect()
        };
        for (conn_id, stream) in drained {
            let _ = stream.shutdown(Shutdown::Both);
            self.sink.on_close(conn_id);
        }
    }
}

/// Active loopback TCP listener that multiplexes local connections onto a
/// `TunnelSink` until explicitly stopped or the session timeout expires.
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
        let mut listeners = Vec::new();
        let primary_addr = if redirect_host == "[::1]" {
            format!("[::1]:{port}")
        } else {
            format!("127.0.0.1:{port}")
        };
        let primary = TcpListener::bind(&primary_addr).map_err(|e| {
            OAuthError::BindFailed(format!("failed to bind {primary_addr}: {e}"))
        })?;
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

        if redirect_host.eq_ignore_ascii_case("localhost") {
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
            deadline: Instant::now() + timeout,
            conns: Mutex::new(HashMap::new()),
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
        Instant::now() >= self.state.deadline
    }

    /// Writes remote response bytes (`SHIM_TCP_DATA`) to the local loopback
    /// connection identified by `conn_id`.
    pub fn send_data(&self, conn_id: u32, data: &[u8]) -> Result<(), OAuthError> {
        if self.state.shutdown.load(Ordering::Acquire) {
            return Err(OAuthError::Closed);
        }
        let mut stream = {
            let map = self.state.conns.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = map.get(&conn_id) else {
                return Err(OAuthError::Closed);
            };
            s.try_clone()
                .map_err(|e| OAuthError::Io(format!("failed to clone connection socket: {e}")))?
        };
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));

        for chunk in data.chunks(MAX_CHUNK_SIZE) {
            stream
                .write_all(chunk)
                .map_err(|e| OAuthError::Io(format!("failed to write to conn {conn_id}: {e}")))?;
        }
        stream
            .flush()
            .map_err(|e| OAuthError::Io(format!("failed to flush conn {conn_id}: {e}")))?;
        Ok(())
    }

    /// Closes a local loopback connection in response to remote `SHIM_TCP_CLOSE`.
    pub fn close_conn(&self, conn_id: u32) {
        self.state.remove_and_shutdown(conn_id);
    }

    /// Stops accepting new connections, closes all active channels, and joins
    /// the accept thread.
    pub fn shutdown(&self) {
        self.state.shutdown.store(true, Ordering::Release);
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

    while !state.is_stopped() {
        let mut accepted_any = false;
        for listener in &listeners {
            match listener.accept() {
                Ok((stream, _peer)) => {
                    accepted_any = true;
                    reap_finished(&mut workers);
                    let conn_id = state.alloc_conn_id();
                    if let Some(handle) = spawn_connection(conn_id, stream, Arc::clone(&state)) {
                        workers.push(handle);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => {
                    if state.is_stopped() {
                        break;
                    }
                }
            }
        }
        if !accepted_any {
            reap_finished(&mut workers);
            thread::sleep(POLL_INTERVAL);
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
) -> Option<JoinHandle<()>> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let _ = stream.set_nodelay(true);

    let writer = stream.try_clone().ok()?;
    {
        let mut map = state.conns.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= MAX_CONNS {
            return None;
        }
        map.insert(conn_id, writer);
    }

    let thread_state = Arc::clone(&state);
    match thread::Builder::new()
        .name(format!("bm-oauth-conn-{conn_id}"))
        .spawn(move || read_loop(conn_id, stream, thread_state))
    {
        Ok(handle) => Some(handle),
        Err(_) => {
            state.remove_and_shutdown(conn_id);
            None
        }
    }
}

fn read_loop(conn_id: u32, mut stream: TcpStream, state: Arc<TunnelState>) {
    state.sink.on_open(conn_id, state.port);
    let mut buf = vec![0u8; MAX_CHUNK_SIZE];
    while !state.is_stopped() {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => state.sink.on_data(conn_id, &buf[..n]),
            Err(e)
                if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    if state.remove_and_shutdown(conn_id) {
        state.sink.on_close(conn_id);
    }
}
