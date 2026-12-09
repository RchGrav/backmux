//! Bounded per-client outgoing byte queue and dedicated writer thread.
//!
//! Each attached ACP client gets a 4 MiB byte budget. Pushing is non-blocking:
//! if a slow client exceeds the budget, only that client is marked overflowed
//! and disconnected so the coordinator and controller never stall.

use std::collections::VecDeque;
use std::io::Write;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

/// Maximum queued outgoing bytes per client before disconnecting it.
pub const MAX_CLIENT_QUEUE_BYTES: usize = 4 * 1024 * 1024;

pub type ClientId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientRole {
    Controller,
    Observer,
}

impl ClientRole {
    pub fn as_str(self) -> &'static str {
        match self {
            ClientRole::Controller => "controller",
            ClientRole::Observer => "observer",
        }
    }
}

pub struct ClientHandle {
    pub writer: ClientWriter,
    pub role: ClientRole,
    pub joined: bool,
}

struct QueueInner {
    lines: VecDeque<String>,
    queued_bytes: usize,
    max_bytes: usize,
    /// Graceful shutdown: drain queued lines, then exit writer thread.
    closing: bool,
    /// Immediate abort (overflow or socket write error): drop queue and exit.
    aborted: bool,
}

/// Cloneable handle to a client's bounded outgoing line queue.
#[derive(Clone)]
pub struct ClientQueue {
    state: Arc<(Mutex<QueueInner>, Condvar)>,
    shutdown_sock: Arc<UnixStream>,
}

/// Owned writer thread handle paired with a `ClientQueue`.
pub struct ClientWriter {
    pub queue: ClientQueue,
    join_handle: Option<JoinHandle<()>>,
}

impl ClientQueue {
    /// Non-blocking enqueue. Returns `false` if the client is closed or would
    /// exceed its byte budget (in which case the client is aborted immediately).
    pub fn try_push(&self, line: String) -> bool {
        let added = line.len().saturating_add(1);
        let (lock, cv) = &*self.state;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        if g.aborted || g.closing {
            return false;
        }
        if g.queued_bytes.saturating_add(added) > g.max_bytes {
            g.aborted = true;
            g.lines.clear();
            g.queued_bytes = 0;
            cv.notify_all();
            drop(g);
            let _ = self.shutdown_sock.shutdown(Shutdown::Both);
            return false;
        }
        g.queued_bytes += added;
        g.lines.push_back(line);
        cv.notify_one();
        true
    }

    /// Aborts the queue immediately and closes the underlying socket.
    pub fn abort(&self) {
        let (lock, cv) = &*self.state;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.aborted = true;
        g.lines.clear();
        g.queued_bytes = 0;
        cv.notify_all();
        drop(g);
        let _ = self.shutdown_sock.shutdown(Shutdown::Both);
    }

    /// Signals the writer thread to flush all already-queued lines and then close.
    pub fn close_and_flush(&self) {
        let (lock, cv) = &*self.state;
        let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
        g.closing = true;
        cv.notify_all();
    }
}

impl ClientWriter {
    pub fn spawn(mut stream: UnixStream, max_bytes: usize) -> std::io::Result<Self> {
        let shutdown_sock = Arc::new(stream.try_clone()?);
        let state = Arc::new((
            Mutex::new(QueueInner {
                lines: VecDeque::new(),
                queued_bytes: 0,
                max_bytes,
                closing: false,
                aborted: false,
            }),
            Condvar::new(),
        ));
        let thread_state = Arc::clone(&state);
        let join_handle = thread::spawn(move || {
            let (lock, cv) = &*thread_state;
            loop {
                let next_line = {
                    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                    while g.lines.is_empty() && !g.closing && !g.aborted {
                        g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                    }
                    if g.aborted {
                        break;
                    }
                    match g.lines.pop_front() {
                        Some(line) => {
                            g.queued_bytes =
                                g.queued_bytes.saturating_sub(line.len().saturating_add(1));
                            line
                        }
                        None => {
                            // `closing` is true and queue is empty.
                            break;
                        }
                    }
                };
                if stream
                    .write_all(next_line.as_bytes())
                    .and_then(|_| stream.write_all(b"\n"))
                    .and_then(|_| stream.flush())
                    .is_err()
                {
                    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                    g.aborted = true;
                    g.lines.clear();
                    g.queued_bytes = 0;
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
        });
        Ok(Self {
            queue: ClientQueue {
                state,
                shutdown_sock,
            },
            join_handle: Some(join_handle),
        })
    }

    pub fn try_push(&self, line: String) -> bool {
        self.queue.try_push(line)
    }

    pub fn abort(&self) {
        self.queue.abort();
    }

    pub fn flush_and_join(mut self) {
        self.queue.close_and_flush();
        if let Some(h) = self.join_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for ClientWriter {
    fn drop(&mut self) {
        self.queue.close_and_flush();
    }
}
