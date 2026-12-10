//! Bounded, non-blocking agent-stdin writer thread with instant shutdown.
//!
//! Caps pending writes by both message count (`MAX_AGENT_WRITE_QUEUE`) and byte
//! volume (`MAX_AGENT_WRITE_BYTES`) so a stalled agent that stops reading stdin
//! cannot grow broker memory without limit. For OS pipe descriptors (`ChildStdin`
//! and `File`), uses `O_NONBLOCK` + `poll(POLLOUT)` paired with a shutdown
//! self-pipe so `stop_and_join()` never hangs on a full pipe buffer.

use std::fs::File;
use std::io::{self, Write};
use std::os::unix::io::AsRawFd;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender, SyncSender, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use crate::acp::client::AcpError;
use crate::acp::server::BrokerEvent;

/// Maximum queued lines waiting to be written to agent stdin.
pub const MAX_AGENT_WRITE_QUEUE: usize = 256;
/// Maximum queued bytes waiting to be written to agent stdin (4 MiB).
pub const MAX_AGENT_WRITE_BYTES: usize = 4 * 1024 * 1024;

/// One line queued for the agent stdin writer thread, confirmed back via
/// `BrokerEvent::AgentWriteDone { write_id, ok }`.
pub(crate) struct AgentWriteReq {
    pub write_id: u64,
    pub line: String,
}

/// Sink trait for agent stdin streams: real OS fds (`ChildStdin`, `File`) expose
/// their fd for non-blocking `poll`-based writes; in-memory test streams return `None`.
pub trait AgentStdinWrite: Write + Send + 'static {
    fn raw_fd(&self) -> Option<libc::c_int> {
        None
    }
}

impl AgentStdinWrite for ChildStdin {
    fn raw_fd(&self) -> Option<libc::c_int> {
        Some(self.as_raw_fd())
    }
}

impl AgentStdinWrite for File {
    fn raw_fd(&self) -> Option<libc::c_int> {
        Some(self.as_raw_fd())
    }
}

/// Bounded sender handle held by `BrokerState`.
#[derive(Clone)]
pub(crate) struct AgentWriteTx {
    tx: SyncSender<AgentWriteReq>,
    queued_bytes: Arc<AtomicUsize>,
}

impl AgentWriteTx {
    /// Enqueues a line without blocking the coordinator loop. Returns an error
    /// immediately if the writer queue is full or the writer thread has exited.
    pub fn try_send(&self, req: AgentWriteReq) -> Result<(), AcpError> {
        let sz = req.line.len().saturating_add(1);
        let prev = self.queued_bytes.fetch_add(sz, Ordering::SeqCst);
        if prev.saturating_add(sz) > MAX_AGENT_WRITE_BYTES {
            self.queued_bytes.fetch_sub(sz, Ordering::SeqCst);
            return Err(AcpError::Io(
                "agent stdin queue full (agent is not reading input)".to_string(),
            ));
        }
        match self.tx.try_send(req) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                self.queued_bytes.fetch_sub(sz, Ordering::SeqCst);
                Err(AcpError::Io(
                    "agent stdin queue full (agent is not reading input)".to_string(),
                ))
            }
            Err(TrySendError::Disconnected(_)) => {
                self.queued_bytes.fetch_sub(sz, Ordering::SeqCst);
                Err(AcpError::Closed)
            }
        }
    }
}

/// Lifecycle handle for the spawned agent stdin writer thread.
pub(crate) struct AgentWriterHandle {
    stopping: Arc<AtomicBool>,
    wake_w: libc::c_int,
    join: Option<JoinHandle<()>>,
}

impl AgentWriterHandle {
    pub fn spawn<W: AgentStdinWrite>(
        mut agent_out: W,
        write_done_tx: Sender<BrokerEvent>,
    ) -> (AgentWriteTx, Self) {
        let (tx, rx) = mpsc::sync_channel::<AgentWriteReq>(MAX_AGENT_WRITE_QUEUE);
        let queued_bytes = Arc::new(AtomicUsize::new(0));
        let queued_bg = Arc::clone(&queued_bytes);
        let stopping = Arc::new(AtomicBool::new(false));
        let stopping_bg = Arc::clone(&stopping);

        let mut fds = [-1 as libc::c_int; 2];
        let (wake_r, wake_w) = if unsafe { libc::pipe(fds.as_mut_ptr()) } == 0 {
            for fd in fds {
                unsafe {
                    let fl = libc::fcntl(fd, libc::F_GETFD);
                    if fl >= 0 {
                        libc::fcntl(fd, libc::F_SETFD, fl | libc::FD_CLOEXEC);
                    }
                    let sf = libc::fcntl(fd, libc::F_GETFL);
                    if sf >= 0 {
                        libc::fcntl(fd, libc::F_SETFL, sf | libc::O_NONBLOCK);
                    }
                }
            }
            (fds[0], fds[1])
        } else {
            (-1, -1)
        };

        let join = thread::spawn(move || {
            let raw_fd = agent_out.raw_fd();
            if let Some(fd) = raw_fd {
                unsafe {
                    let sf = libc::fcntl(fd, libc::F_GETFL);
                    if sf >= 0 {
                        libc::fcntl(fd, libc::F_SETFL, sf | libc::O_NONBLOCK);
                    }
                }
            }
            for req in rx {
                let sz = req.line.len().saturating_add(1);
                queued_bg.fetch_sub(sz, Ordering::SeqCst);
                if stopping_bg.load(Ordering::SeqCst) {
                    let _ = write_done_tx.send(BrokerEvent::AgentWriteDone {
                        write_id: req.write_id,
                        ok: false,
                    });
                    break;
                }
                let ok = match raw_fd {
                    Some(fd) => write_nonblocking_line(fd, &req.line, wake_r, &stopping_bg),
                    None => agent_out
                        .write_all(req.line.as_bytes())
                        .and_then(|_| agent_out.write_all(b"\n"))
                        .and_then(|_| agent_out.flush())
                        .is_ok(),
                };
                let _ = write_done_tx.send(BrokerEvent::AgentWriteDone {
                    write_id: req.write_id,
                    ok,
                });
                if !ok {
                    break;
                }
            }
            if wake_r >= 0 {
                unsafe { libc::close(wake_r) };
            }
        });

        let handle = Self { stopping, wake_w, join: Some(join) };
        (AgentWriteTx { tx, queued_bytes }, handle)
    }

    pub fn stop_and_join(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        if self.wake_w >= 0 {
            let b: u8 = 1;
            let _ = unsafe { libc::write(self.wake_w, &b as *const u8 as *const libc::c_void, 1) };
            unsafe { libc::close(self.wake_w) };
            self.wake_w = -1;
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for AgentWriterHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn write_nonblocking_line(
    fd: libc::c_int,
    line: &str,
    wake_r: libc::c_int,
    stopping: &AtomicBool,
) -> bool {
    let mut buf = Vec::with_capacity(line.len() + 1);
    buf.extend_from_slice(line.as_bytes());
    buf.push(b'\n');
    let mut off = 0usize;
    while off < buf.len() {
        if stopping.load(Ordering::SeqCst) {
            return false;
        }
        let n = unsafe {
            libc::write(
                fd,
                buf.as_ptr().add(off) as *const libc::c_void,
                buf.len() - off,
            )
        };
        if n > 0 {
            off += n as usize;
            continue;
        }
        if n == 0 {
            return false;
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if err.kind() != io::ErrorKind::WouldBlock {
            return false;
        }
        if !wait_writable_or_stop(fd, wake_r, stopping) {
            return false;
        }
    }
    true
}

fn wait_writable_or_stop(fd: libc::c_int, wake_r: libc::c_int, stopping: &AtomicBool) -> bool {
    loop {
        if stopping.load(Ordering::SeqCst) {
            return false;
        }
        let mut pfds = [
            libc::pollfd { fd, events: libc::POLLOUT, revents: 0 },
            libc::pollfd { fd: wake_r, events: libc::POLLIN, revents: 0 },
        ];
        let nfds = if wake_r >= 0 { 2 } else { 1 };
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, -1) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return false;
        }
        if nfds == 2 && (pfds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
            return false;
        }
        if (pfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            return false;
        }
        if (pfds[0].revents & libc::POLLOUT) != 0 {
            return true;
        }
    }
}
