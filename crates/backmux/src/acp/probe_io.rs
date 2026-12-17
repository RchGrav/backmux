//! Event-driven pipe I/O and process-group lifecycle helpers for ACP probing.
//!
//! Uses `poll(2)` over the probe child's stdout pipe and a `CancelPipe` read
//! descriptor — zero sleeps, zero polling loops — and isolates each probe in
//! its own process group (`setpgid(0, 0)`) so wrapper grandchildren exit on
//! timeout, cancellation, or drop.

use std::io::{self, ErrorKind, Write};
use std::os::unix::io::RawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde_json::Value;

const MAX_LINE_BYTES: usize = 256 * 1024;

/// Event-driven cancel signal backed by an `AtomicBool` and a pipe whose write
/// end is closed on cancel, waking all threads blocked in `poll(2)`.
pub struct CancelPipe {
    cancelled: AtomicBool,
    read_fd: RawFd,
    write_fd: Mutex<Option<RawFd>>,
}

/// Creates a close-on-exec pipe atomically on Linux (`pipe2`), falling back to
/// `pipe` + `fcntl(FD_CLOEXEC)` on platforms without `pipe2`.
pub(crate) fn pipe_cloexec() -> io::Result<[RawFd; 2]> {
    let mut fds = [-1i32; 2];
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `fds` is a valid 2-int buffer for pipe2(2).
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `fds` is a valid 2-int buffer for pipe(2).
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            // SAFETY: setting FD_CLOEXEC on newly opened pipe descriptors.
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
    }
    Ok(fds)
}

impl CancelPipe {
    pub fn new() -> io::Result<Arc<Self>> {
        let fds = pipe_cloexec()?;
        // SAFETY: setting O_NONBLOCK on our read end.
        unsafe {
            let flags = libc::fcntl(fds[0], libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(fds[0], libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
        Ok(Arc::new(Self {
            cancelled: AtomicBool::new(false),
            read_fd: fds[0],
            write_fd: Mutex::new(Some(fds[1])),
        }))
    }

    /// Creates a `CancelPipe`, falling back to an unarmed atomic-only flag if
    /// file descriptors are exhausted (`EMFILE`).
    pub fn new_or_unarmed() -> Arc<Self> {
        Self::new().unwrap_or_else(|_| {
            Arc::new(Self {
                cancelled: AtomicBool::new(false),
                read_fd: -1,
                write_fd: Mutex::new(None),
            })
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        if let Some(wfd) = self.write_fd.lock().unwrap_or_else(|e| e.into_inner()).take() {
            // Write a wakeup byte before closing so `read_fd` becomes readable
            // immediately even if a short-lived forked child briefly inherits `wfd`.
            let byte: u8 = 1;
            // SAFETY: `wfd` is owned exclusively by this `CancelPipe` and closed once.
            unsafe {
                let _ = libc::write(wfd, (&byte as *const u8).cast(), 1);
                libc::close(wfd);
            }
        }
    }

    pub(crate) fn flag(&self) -> &AtomicBool { &self.cancelled }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn read_fd(&self) -> RawFd {
        self.read_fd
    }
}

impl Drop for CancelPipe {
    fn drop(&mut self) {
        self.cancel();
        if self.read_fd >= 0 {
            // SAFETY: `read_fd` is owned exclusively by this `CancelPipe`.
            unsafe {
                libc::close(self.read_fd);
            }
        }
    }
}

/// Event-driven 1-slot semaphore backed by a 1-byte cloexec pipe so parallel
/// probe threads serialize adapter spawns while honoring BOTH `deadline` and
/// `CancelPipe` via `poll(2)` (zero polling, instant Esc wake).
pub(crate) struct SpawnGate {
    read_fd: RawFd,
    write_fd: RawFd,
}

pub(crate) struct SpawnGateGuard<'a> {
    gate: &'a SpawnGate,
}

impl SpawnGate {
    /// Returns the process-wide spawn gate, lazily initializing it without
    /// caching transient creation failures.
    pub(crate) fn global() -> io::Result<&'static Self> {
        static GATE: OnceLock<SpawnGate> = OnceLock::new();
        static INIT: Mutex<()> = Mutex::new(());
        if let Some(g) = GATE.get() {
            return Ok(g);
        }
        let _guard = INIT.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(g) = GATE.get() {
            return Ok(g);
        }
        let g = Self::new()?;
        let _ = GATE.set(g);
        GATE.get()
            .ok_or_else(|| io::Error::other("spawn gate unavailable"))
    }

    pub(crate) fn new() -> io::Result<Self> {
        let [rfd, wfd] = pipe_cloexec()?;
        set_nonblock(rfd);
        let tok: u8 = b'T';
        let n = unsafe { libc::write(wfd, (&tok as *const u8).cast(), 1) };
        if n != 1 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(rfd);
                libc::close(wfd);
            }
            return Err(err);
        }
        Ok(Self {
            read_fd: rfd,
            write_fd: wfd,
        })
    }

    pub(crate) fn acquire(
        &self,
        deadline: Instant,
        cancel: &CancelPipe,
    ) -> Result<SpawnGateGuard<'_>, ReadErr> {
        loop {
            if cancel.is_cancelled() {
                return Err(ReadErr::Cancelled);
            }
            let mut tok: u8 = 0;
            let n = unsafe { libc::read(self.read_fd, (&mut tok as *mut u8).cast(), 1) };
            if n == 1 {
                return Ok(SpawnGateGuard { gate: self });
            }
            if n < 0 {
                let e = io::Error::last_os_error().raw_os_error();
                if e == Some(libc::EINTR) {
                    continue;
                }
                if e != Some(libc::EAGAIN) && e != Some(libc::EWOULDBLOCK) {
                    return Err(ReadErr::Io(format!("spawn gate read failed: {e:?}")));
                }
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Err(ReadErr::Timeout);
            }
            let timeout_ms = rem.as_millis().min(i32::MAX as u128) as libc::c_int;
            let mut pfds = [
                libc::pollfd {
                    fd: self.read_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: cancel.read_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];
            let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout_ms) };
            if rc < 0 {
                if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(ReadErr::Io(io::Error::last_os_error().to_string()));
            }
            if rc == 0 {
                return Err(ReadErr::Timeout);
            }
            if pfds[1].revents != 0 || cancel.is_cancelled() {
                return Err(ReadErr::Cancelled);
            }
        }
    }
}

impl Drop for SpawnGateGuard<'_> {
    fn drop(&mut self) {
        let tok: u8 = b'T';
        loop {
            let n = unsafe { libc::write(self.gate.write_fd, (&tok as *const u8).cast(), 1) };
            if n < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
    }
}

impl Drop for SpawnGate {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.read_fd);
            libc::close(self.write_fd);
        }
    }
}

#[derive(Debug)]
pub(crate) enum ReadErr {
    Timeout,
    Cancelled,
    Eof,
    Io(String),
}

pub(crate) fn set_nonblock(fd: RawFd) {
    // SAFETY: valid file descriptor owned by the caller.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

/// Reads newline-delimited JSON-RPC responses from `stdout_fd` until a
/// response with `id == expected_id` arrives, `deadline` elapses, or `cancel`
/// fires.
pub(crate) fn read_response_for_id(
    stdout_fd: RawFd,
    buf: &mut Vec<u8>,
    expected_id: u64,
    deadline: Instant,
    cancel: &CancelPipe,
) -> Result<Value, ReadErr> {
    loop {
        if let Some(value) = read_message(stdout_fd, buf, deadline, cancel, None)? {
            if value.get("method").is_none() && value["id"].as_u64() == Some(expected_id) {
                return Ok(value);
            }
        }
    }
}

/// Returns one complete message or `None` when the optional gateway signal
/// arrives. The caller retains bytes belonging to later or partial messages.
pub(crate) fn read_message(
    stdout_fd: RawFd,
    buf: &mut Vec<u8>,
    deadline: Instant,
    cancel: &CancelPipe,
    signal: Option<&CancelPipe>,
) -> Result<Option<Value>, ReadErr> {
    let mut chunk = [0u8; 4096];
    let mut scanned = 0;
    loop {
        if cancel.is_cancelled() {
            return Err(ReadErr::Cancelled);
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(ReadErr::Timeout);
        }
        if signal.is_some_and(CancelPipe::is_cancelled) {
            return Ok(None);
        }
        let newline = buf[scanned..].iter().position(|&b| b == b'\n').map(|n| n + scanned);
        if newline.unwrap_or(buf.len()) > MAX_LINE_BYTES {
            return Err(ReadErr::Io("oversized ACP line".into()));
        }
        if let Some(nl) = newline {
            let value = serde_json::from_slice::<Value>(&buf[..nl]);
            buf.drain(..=nl);
            if let Ok(value) = value {
                return Ok(Some(value));
            }
            scanned = 0;
            continue;
        }
        scanned = buf.len();
        let timeout_ms = rem.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
        let mut pfds = [
            libc::pollfd { fd: stdout_fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: cancel.read_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: signal.map_or(-1, CancelPipe::read_fd), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: all descriptors are borrowed for the duration of the call.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as _, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(ReadErr::Io(err.to_string()));
        }
        if rc == 0 {
            return Err(ReadErr::Timeout);
        }
        if pfds[1].revents != 0 || cancel.is_cancelled() {
            return Err(ReadErr::Cancelled);
        }
        if pfds[0].revents != 0 {
            // SAFETY: reading into valid `chunk` slice from `stdout_fd`.
            let n = unsafe { libc::read(stdout_fd, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) {
                    continue;
                }
                return Err(ReadErr::Io(err.to_string()));
            }
            if n == 0 {
                return Err(ReadErr::Eof);
            }
            buf.extend_from_slice(&chunk[..n as usize]);
        }
    }
}

/// Waits briefly via `poll(2)` for `stdout_fd` to reach EOF after stdin is
/// closed, letting a cooperative adapter exit cleanly before SIGKILL.
pub(crate) fn wait_stdout_eof(stdout_fd: RawFd, deadline: Instant, cancel: &CancelPipe) {
    let mut drain = [0u8; 1024];
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return;
        }
        let timeout_ms = rem.as_millis().min(i32::MAX as u128) as libc::c_int;
        let mut pfds = [
            libc::pollfd { fd: stdout_fd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: cancel.read_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: `pfds` points to 2 initialized `pollfd` entries.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout_ms) };
        if rc <= 0 || pfds[1].revents != 0 {
            return;
        }
        if pfds[0].revents != 0 {
            // SAFETY: draining into `drain` to observe EOF.
            let n = unsafe { libc::read(stdout_fd, drain.as_mut_ptr().cast(), drain.len()) };
            if n <= 0 {
                return;
            }
        }
    }
}

/// Writes a single JSON-RPC message line to the adapter's stdin pipe, handling
/// `BrokenPipe` cleanly so closed pipes never abort the probe or interface.
pub(crate) fn write_rpc(stdin: &mut impl Write, msg: &Value) -> Result<(), String> {
    let line = serde_json::to_string(msg).map_err(|e| e.to_string())?;
    let res = stdin
        .write_all(line.as_bytes())
        .and_then(|_| stdin.write_all(b"\n"))
        .and_then(|_| stdin.flush());
    match res {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Err("adapter closed input".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn gateway_arrival_and_cancellation_take_priority_over_buffered_responses() {
        let cancel = CancelPipe::new().unwrap();
        let signal = CancelPipe::new().unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut buf = b"{\"id\":1}\n{\"id\":2}\n".to_vec();
        signal.cancel();
        assert!(read_message(-1, &mut buf, deadline, &cancel, Some(&signal)).unwrap().is_none());
        assert_eq!(read_response_for_id(-1, &mut buf, 1, deadline, &cancel).unwrap()["id"], 1);
        cancel.cancel();
        assert!(matches!(read_message(-1, &mut buf, deadline, &cancel, None), Err(ReadErr::Cancelled)));
        assert_eq!(buf, b"{\"id\":2}\n");
    }

    #[test]
    fn oversized_lines_with_a_trailing_newline_are_rejected() {
        let mut buf = vec![b' '; MAX_LINE_BYTES + 1];
        buf.extend_from_slice(b"{}\n");
        let cancel = CancelPipe::new().unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        assert!(matches!(read_message(-1, &mut buf, deadline, &cancel, None), Err(ReadErr::Io(_))));
    }
}
