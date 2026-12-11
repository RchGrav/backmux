//! Event-driven wakeup pipe for `backmux interface` (`AGENTS.md`: Events, not polling).
//!
//! Background threads (ACP broker socket reader, registry loader, installer)
//! write one byte to the wakeup pipe whenever they enqueue an event, and so
//! does every `SIGWINCH`, whichever thread takes it. The UI
//! loop blocks in `poll(2)` on stdin and the pipe read end with an infinite
//! timeout (`-1`) when idle (zero timer wakeups) and a 1 s display clock
//! timeout only while an agent turn is actively running.

use std::io;
use std::os::unix::io::RawFd;
use std::sync::Arc;

#[derive(Debug)]
struct WakePipe {
    tx: RawFd,
}

impl Drop for WakePipe {
    fn drop(&mut self) {
        // SAFETY: `tx` is an owned file descriptor created by `pipe(2)`.
        unsafe {
            libc::close(self.tx);
        }
    }
}

/// Cloneable sender given to background threads to wake the UI event loop.
#[derive(Debug, Clone)]
pub struct WakeSender {
    inner: Arc<WakePipe>,
}

impl WakeSender {
    /// Signals the UI loop to wake up immediately. Non-blocking and safe from any thread.
    pub fn wake(&self) {
        let byte: u8 = b'w';
        // SAFETY: `tx` is valid and non-blocking; writing one byte is atomic and
        // EAGAIN merely means a wakeup byte is already buffered in the pipe.
        unsafe {
            let _ = libc::write(self.inner.tx, (&byte as *const u8).cast(), 1);
        }
    }
}

/// Result of one `poll(2)` wait on stdin and the wakeup pipe.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WakeReady {
    pub stdin: bool,
    pub wakeup: bool,
    pub interrupted: bool,
    pub timed_out: bool,
}

/// Owns the read end of the wakeup self-pipe and creates `WakeSender` handles.
#[derive(Debug)]
pub struct Wakeup {
    rx: RawFd,
    /// The terminal input polled with the pipe: stdin, or a test's own pipe.
    input: RawFd,
    sender: WakeSender,
    /// The `SIGWINCH` handler writing to the pipe, removed on drop.
    resize_hook: Option<signal_hook::SigId>,
}

impl Wakeup {
    /// Creates a non-blocking, close-on-exec self-pipe polling stdin and wake events.
    pub fn new() -> io::Result<Self> {
        let mut w = Self::with_input(libc::STDIN_FILENO)?;
        w.wake_on_resize()?;
        Ok(w)
    }

    /// Creates a wakeup self-pipe that does NOT poll stdin (for headless `-p` mode,
    /// where stdin may be `/dev/null` and always readable).
    pub fn without_input() -> io::Result<Self> {
        Self::with_input(-1)
    }

    fn with_input(input: RawFd) -> io::Result<Self> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` is a valid 2-element array for `pipe(2)`.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        for &fd in &fds {
            // SAFETY: `fd` was just returned by `pipe(2)`.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags >= 0 {
                    libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
                }
                let fd_flags = libc::fcntl(fd, libc::F_GETFD);
                if fd_flags >= 0 {
                    libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
                }
            }
        }
        Ok(Self {
            rx: fds[0],
            input,
            sender: WakeSender {
                inner: Arc::new(WakePipe { tx: fds[1] }),
            },
            resize_hook: None,
        })
    }

    /// Writes to the pipe on every `SIGWINCH`. The kernel may hand the signal
    /// to any thread, and only that thread's `poll(2)` is interrupted, so
    /// without this a resize could leave the loop asleep on a stale layout.
    fn wake_on_resize(&mut self) -> io::Result<()> {
        let id = signal_hook::low_level::pipe::register_raw(libc::SIGWINCH, self.sender.inner.tx)?;
        self.resize_hook = Some(id);
        Ok(())
    }

    /// Returns a cloneable sender for background threads.
    pub fn sender(&self) -> WakeSender {
        self.sender.clone()
    }

    /// Drains any buffered wakeup bytes so the pipe returns to non-readable.
    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: `rx` is valid and non-blocking.
            let n = unsafe { libc::read(self.rx, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
        }
    }

    /// Blocks until stdin is readable, a wakeup arrives, a signal interrupts
    /// `poll(2)` (such as `SIGWINCH`), or `timeout_ms` expires (`-1` = infinite).
    pub fn wait(&self, timeout_ms: i32) -> io::Result<WakeReady> {
        let mut pfds = [
            libc::pollfd {
                fd: self.input,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.rx,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: `pfds` is a valid 2-element array of `pollfd`.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Ok(WakeReady {
                    interrupted: true,
                    ..WakeReady::default()
                });
            }
            return Err(err);
        }
        if rc == 0 {
            return Ok(WakeReady {
                timed_out: true,
                ..WakeReady::default()
            });
        }
        let wakeup = (pfds[1].revents & libc::POLLIN) != 0;
        if wakeup {
            self.drain();
        }
        let stdin = self.input >= 0 && (pfds[0].revents & (libc::POLLIN | libc::POLLHUP)) != 0;
        Ok(WakeReady {
            stdin,
            wakeup,
            interrupted: false,
            timed_out: false,
        })
    }
}

impl Drop for Wakeup {
    fn drop(&mut self) {
        // The handler writes to the pipe by descriptor number: remove it while
        // the descriptor is still open.
        if let Some(id) = self.resize_hook.take() {
            signal_hook::low_level::unregister(id);
        }
        // SAFETY: `rx` is an owned file descriptor created by `pipe(2)`.
        unsafe {
            libc::close(self.rx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_triggers_immediately_and_drains_cleanly() {
        // A pipe nobody writes to stands in for an idle terminal: the test
        // process's own stdin may be /dev/null, which always reads as ready.
        let mut input = [0 as libc::c_int; 2];
        // SAFETY: `input` is a valid 2-element array for `pipe(2)`.
        assert_eq!(unsafe { libc::pipe(input.as_mut_ptr()) }, 0);
        let w = Wakeup::with_input(input[0]).unwrap();
        let tx = w.sender();
        tx.wake();
        let r = w.wait(1000).unwrap();
        assert!(r.wakeup);
        // After draining, a 0 ms wait returns timed_out with no wakeup.
        let r2 = w.wait(0).unwrap();
        assert!(!r2.wakeup);
        assert!(r2.timed_out);
        drop(w);
        // SAFETY: both ends were returned by `pipe(2)` above and are not used again.
        unsafe {
            libc::close(input[0]);
            libc::close(input[1]);
        }
    }

    #[test]
    fn a_resize_taken_by_another_thread_wakes_the_wait() {
        let mut input = [0 as libc::c_int; 2];
        // SAFETY: `input` is a valid 2-element array for `pipe(2)`.
        assert_eq!(unsafe { libc::pipe(input.as_mut_ptr()) }, 0);
        let mut w = Wakeup::with_input(input[0]).unwrap();
        w.wake_on_resize().unwrap();
        // `raise` sends the signal to the calling thread, so this thread's
        // poll(2) is not interrupted: only the pipe can wake it.
        std::thread::spawn(|| signal_hook::low_level::raise(libc::SIGWINCH).unwrap())
            .join()
            .unwrap();
        let r = w.wait(2000).unwrap();
        assert!(r.wakeup, "a resize on another thread did not wake the wait: {r:?}");
        drop(w);
        // SAFETY: both ends were returned by `pipe(2)` above and are not used again.
        unsafe {
            libc::close(input[0]);
            libc::close(input[1]);
        }
    }

    #[test]
    fn without_input_blocks_until_timeout_or_wake_without_spinning() {
        let w = Wakeup::without_input().unwrap();
        let t0 = std::time::Instant::now();
        let r = w.wait(25).unwrap();
        assert!(r.timed_out);
        assert!(!r.stdin);
        assert!(!r.wakeup);
        assert!(t0.elapsed() >= std::time::Duration::from_millis(15));
        w.sender().wake();
        let r2 = w.wait(1000).unwrap();
        assert!(r2.wakeup);
        assert!(!r2.stdin);
    }
}
