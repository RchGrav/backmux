//! Per-client outgoing queue and writer thread for the ACP broker.
//!
//! Each attached client has its own writer thread. The coordinator never
//! blocks on a client: it pushes lines into the client's queue, which holds
//! at most `MAX_CLIENT_QUEUE_BYTES`. A client whose queue would exceed the
//! limit is disconnected. A replay of the event log is a queue entry of its
//! own: the writer thread streams it from the log file, so a long history
//! does not count against the limit, and lines pushed after it are written
//! after it, in order.

use std::collections::VecDeque;
use std::io::{BufWriter, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::acp::event_log::EventLog;
use crate::acp::server_replay::replay_notifications_for;

/// Maximum queued outgoing bytes per client before disconnecting it.
pub const MAX_CLIENT_QUEUE_BYTES: usize = 4 * 1024 * 1024;

/// Longest time a write to one client may make no progress (`SO_SNDTIMEO`),
/// and the longest time shutdown waits for all clients to drain.
pub const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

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
    pub standard_resume: bool,
    /// False until the client sends its first message other than
    /// `_backmux/ping`. A connection that is never registered (a liveness
    /// probe) cannot take the controller slot and causes no events.
    pub registered: bool,
    /// The name the client gave in `initialize` (`_meta.backmux.client.name`).
    pub name: Option<String>,
}

/// Why a push to a client failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushError {
    /// The line would exceed the client's queue limit; the client is aborted.
    Overflow,
    /// The client is already closed or aborted (for example, a write failed).
    Closed,
}

/// The records `after_seq < seq <= upto_seq` of the log segment at `path`,
/// sent as replay notifications.
pub struct ReplayJob {
    pub path: PathBuf,
    pub after_seq: u64,
    pub upto_seq: u64,
    pub session_id: String,
    pub synthesize_prompts: bool,
}

enum Item {
    Line(String),
    Replay(ReplayJob),
}

struct QueueInner {
    items: VecDeque<Item>,
    queued_bytes: usize,
    max_bytes: usize,
    /// Graceful shutdown: drain queued items, then exit writer thread.
    closing: bool,
    /// Immediate abort (overflow or socket write error): drop queue and exit.
    aborted: bool,
    /// Set by the writer thread when it exits.
    done: bool,
    /// Set when a write to the socket failed.
    write_failed: bool,
}

/// Cloneable handle to a client's bounded outgoing queue.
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
    fn lock(&self) -> std::sync::MutexGuard<'_, QueueInner> {
        self.state.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Non-blocking enqueue of one line. On `Overflow` the client is aborted.
    pub fn try_push(&self, line: String) -> Result<(), PushError> {
        let added = line.len().saturating_add(1);
        let mut g = self.lock();
        if g.aborted || g.closing {
            return Err(PushError::Closed);
        }
        if g.queued_bytes.saturating_add(added) > g.max_bytes {
            drop(g);
            self.abort();
            return Err(PushError::Overflow);
        }
        g.queued_bytes += added;
        g.items.push_back(Item::Line(line));
        self.state.1.notify_all();
        Ok(())
    }

    /// Enqueues a replay. It does not count against the queue limit.
    pub fn push_replay(&self, job: ReplayJob) -> Result<(), PushError> {
        let mut g = self.lock();
        if g.aborted || g.closing {
            return Err(PushError::Closed);
        }
        g.items.push_back(Item::Replay(job));
        self.state.1.notify_all();
        Ok(())
    }

    /// Aborts the queue immediately and closes the underlying socket.
    pub fn abort(&self) {
        let mut g = self.lock();
        g.aborted = true;
        g.items.clear();
        g.queued_bytes = 0;
        self.state.1.notify_all();
        drop(g);
        let _ = self.shutdown_sock.shutdown(Shutdown::Both);
    }

    /// True when the writer thread stopped because a write failed.
    pub fn write_failed(&self) -> bool {
        self.lock().write_failed
    }

    fn is_aborted(&self) -> bool {
        self.lock().aborted
    }

    /// Signals the writer thread to write all queued items and then close.
    pub fn close_and_flush(&self) {
        let mut g = self.lock();
        g.closing = true;
        self.state.1.notify_all();
    }

    /// Waits until the writer thread has exited or `deadline` passes.
    fn wait_done_until(&self, deadline: Instant) -> bool {
        let mut g = self.lock();
        while !g.done {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            g = self
                .state
                .1
                .wait_timeout(g, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }

    /// Takes the next item, waiting for one; `None` means the thread exits.
    fn next_item(&self) -> Option<Item> {
        let mut g = self.lock();
        while g.items.is_empty() && !g.closing && !g.aborted {
            g = self.state.1.wait(g).unwrap_or_else(|e| e.into_inner());
        }
        if g.aborted {
            return None;
        }
        let item = g.items.pop_front()?;
        if let Item::Line(line) = &item {
            g.queued_bytes = g.queued_bytes.saturating_sub(line.len().saturating_add(1));
        }
        Some(item)
    }
}

fn write_line(stream: &mut impl Write, line: &str) -> std::io::Result<()> {
    stream.write_all(line.as_bytes())?;
    stream.write_all(b"\n")
}

/// Streams a replay to `stream`. Returns false on a write or read error, or
/// when the queue was aborted.
fn stream_replay(stream: &UnixStream, job: &ReplayJob, queue: &ClientQueue) -> bool {
    let mut out = BufWriter::with_capacity(64 * 1024, stream);
    let mut ok = true;
    let read = EventLog::stream_from(&job.path, job.after_seq, |rec| {
        if rec.seq > job.upto_seq {
            return false;
        }
        if !job.synthesize_prompts && rec.dir == super::event_log::EventDir::C2a {
            return true;
        }
        for notif in replay_notifications_for(&rec, &job.session_id) {
            let Ok(line) = serde_json::to_string(&notif) else {
                continue;
            };
            if queue.is_aborted() || write_line(&mut out, &line).is_err() {
                ok = false;
                return false;
            }
        }
        true
    });
    ok && read.is_ok() && out.flush().is_ok()
}

impl ClientWriter {
    /// Starts the writer thread for `stream`. Writes that make no progress
    /// for `CLIENT_WRITE_TIMEOUT` fail, and the client is then closed.
    pub fn spawn(stream: UnixStream, max_bytes: usize) -> std::io::Result<Self> {
        stream.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT))?;
        let shutdown_sock = Arc::new(stream.try_clone()?);
        let state = Arc::new((
            Mutex::new(QueueInner {
                items: VecDeque::new(),
                queued_bytes: 0,
                max_bytes,
                closing: false,
                aborted: false,
                done: false,
                write_failed: false,
            }),
            Condvar::new(),
        ));
        let queue = ClientQueue {
            state,
            shutdown_sock,
        };
        let thread_queue = queue.clone();
        let join_handle = thread::spawn(move || {
            let mut stream = stream;
            while let Some(item) = thread_queue.next_item() {
                let ok = match item {
                    Item::Line(line) => {
                        write_line(&mut stream, &line).and_then(|_| stream.flush()).is_ok()
                    }
                    Item::Replay(job) => stream_replay(&stream, &job, &thread_queue),
                };
                if !ok {
                    let mut g = thread_queue.lock();
                    g.write_failed = !g.aborted;
                    g.aborted = true;
                    g.items.clear();
                    g.queued_bytes = 0;
                    break;
                }
            }
            let _ = stream.shutdown(Shutdown::Both);
            thread_queue.lock().done = true;
            thread_queue.state.1.notify_all();
        });
        Ok(Self {
            queue,
            join_handle: Some(join_handle),
        })
    }

    pub fn try_push(&self, line: String) -> Result<(), PushError> {
        self.queue.try_push(line)
    }

    pub fn push_replay(&self, job: ReplayJob) -> Result<(), PushError> {
        self.queue.push_replay(job)
    }

    pub fn abort(&self) {
        self.queue.abort();
    }
}

/// Lets every writer write what is queued, then joins them. A client that
/// has not drained when `timeout` has passed (overall, not per client) is
/// aborted, so a client that stopped reading cannot delay shutdown.
pub fn flush_and_join_all(writers: Vec<ClientWriter>, timeout: Duration) {
    for w in &writers {
        w.queue.close_and_flush();
    }
    let deadline = Instant::now() + timeout;
    for mut w in writers {
        if !w.queue.wait_done_until(deadline) {
            w.queue.abort();
        }
        if let Some(h) = w.join_handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for ClientWriter {
    fn drop(&mut self) {
        self.queue.close_and_flush();
    }
}
