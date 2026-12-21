//! Event-driven cancellation pipe (`poll(2)` / `pipe2(O_CLOEXEC)`).
use std::io;
use std::os::unix::io::RawFd;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) fn pipe_cloexec() -> io::Result<[RawFd; 2]> {
    let mut fds = [-1i32; 2];
    #[cfg(target_os = "linux")]
    {
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for fd in fds {
            unsafe {
                libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
    }
    Ok(fds)
}

/// Event-driven cancel signal backed by an `AtomicBool` and a pipe whose write
/// end is woken and closed on cancel.
pub struct CancelPipe {
    cancelled: AtomicBool,
    read_fd: RawFd,
    write_fd: Mutex<Option<RawFd>>,
}

impl CancelPipe {
    pub fn new() -> io::Result<Arc<Self>> {
        let fds = pipe_cloexec()?;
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
            let byte: u8 = 1;
            unsafe {
                let _ = libc::write(wfd, (&byte as *const u8).cast(), 1);
                libc::close(wfd);
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }

    pub fn read_fd(&self) -> RawFd {
        self.read_fd
    }

    /// Block until cancelled or `timeout` elapses. Returns `true` if cancelled.
    pub fn wait(&self, timeout: Duration) -> bool {
        if self.is_cancelled() {
            return true;
        }
        if self.read_fd < 0 {
            return false;
        }
        let mut pfd = libc::pollfd {
            fd: self.read_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
        let rc = unsafe { libc::poll(&mut pfd, 1, ms.max(1)) };
        self.is_cancelled() || rc > 0
    }
}

impl Drop for CancelPipe {
    fn drop(&mut self) {
        self.cancel();
        if self.read_fd >= 0 {
            unsafe {
                libc::close(self.read_fd);
            }
        }
    }
}

/// Wait for `child` to exit while honoring `deadline` and `cancel`.
pub fn wait_child_cancellable(
    child: &mut Child,
    deadline: Instant,
    cancel: &CancelPipe,
) -> Result<std::process::ExitStatus, String> {
    loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {}
            Err(e) => return Err(format!("wait failed: {e}")),
        }
        let now = Instant::now();
        if now >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timed out".into());
        }
        let slice = deadline
            .saturating_duration_since(now)
            .min(Duration::from_millis(50));
        let _ = cancel.wait(slice);
    }
}

/// Spawn a quiet helper command with stdout/stderr piped and wait cancellably.
pub fn run_command_cancellable(
    cmd: &mut Command,
    timeout: Duration,
    cancel: &CancelPipe,
) -> Result<(std::process::ExitStatus, String), String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    let deadline = Instant::now() + timeout;
    let status = wait_child_cancellable(&mut child, deadline, cancel)?;
    let out = child
        .wait_with_output()
        .map_err(|e| format!("read output failed: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok((status, text))
}
