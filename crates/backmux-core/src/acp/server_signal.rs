//! Self-pipe signal watcher translating `SIGTERM`/`SIGINT` into
//! `BrokerEvent::Shutdown` so `run_acp_server` exits via normal Rust `Drop`.

#[cfg(unix)]
use std::io;
#[cfg(unix)]
use std::sync::atomic::{AtomicI32, Ordering};
#[cfg(unix)]
use std::sync::mpsc::{Receiver, Sender};
#[cfg(unix)]
use std::thread::{self, JoinHandle};

#[cfg(unix)]
use crate::acp::server::BrokerEvent;

#[cfg(unix)]
static SIGNAL_WAKE_FD: AtomicI32 = AtomicI32::new(-1);

#[cfg(unix)]
extern "C" fn handle_shutdown_signal(_sig: libc::c_int) {
    let fd = SIGNAL_WAKE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let b: u8 = b's';
        unsafe {
            let _ = libc::write(fd, &b as *const u8 as *const libc::c_void, 1);
        }
    }
}

#[cfg(unix)]
pub(crate) fn nonblock_cloexec_pipe() -> io::Result<(libc::c_int, libc::c_int)> {
    let mut fds = [-1 as libc::c_int; 2];
    #[cfg(target_os = "linux")]
    {
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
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
                let fl = libc::fcntl(fd, libc::F_GETFL);
                let _ = libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
                let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
    }
    Ok((fds[0], fds[1]))
}

#[cfg(unix)]
pub(crate) struct ShutdownSignalGuard {
    sig_r: libc::c_int,
    sig_w: libc::c_int,
    stop_w: libc::c_int,
    old_term: libc::sigaction,
    old_int: libc::sigaction,
    thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
impl ShutdownSignalGuard {
    pub(crate) fn install(ready_rx: Receiver<Sender<BrokerEvent>>) -> Option<Self> {
        let (sig_r, sig_w) = nonblock_cloexec_pipe().ok()?;
        let (stop_r, stop_w) = match nonblock_cloexec_pipe() {
            Ok(p) => p,
            Err(_) => {
                unsafe {
                    libc::close(sig_r);
                    libc::close(sig_w);
                }
                return None;
            }
        };
        if SIGNAL_WAKE_FD
            .compare_exchange(-1, sig_w, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            unsafe {
                libc::close(sig_r);
                libc::close(sig_w);
                libc::close(stop_r);
                libc::close(stop_w);
            }
            return None;
        }

        let mut sa: libc::sigaction = unsafe { std::mem::zeroed() };
        sa.sa_sigaction = handle_shutdown_signal as *const () as usize;
        unsafe {
            libc::sigemptyset(&mut sa.sa_mask);
        }
        sa.sa_flags = libc::SA_RESTART;
        let mut old_term: libc::sigaction = unsafe { std::mem::zeroed() };
        let mut old_int: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe {
            libc::sigaction(libc::SIGTERM, &sa, &mut old_term);
            libc::sigaction(libc::SIGINT, &sa, &mut old_int);
        }

        let handle = thread::spawn(move || {
            if let Ok(tx) = ready_rx.recv() {
                let mut pfds = [
                    libc::pollfd {
                        fd: sig_r,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: stop_r,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                ];
                loop {
                    let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
                    if rc < 0 {
                        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        break;
                    }
                    if (pfds[0].revents & libc::POLLIN) != 0 {
                        let _ = tx.send(BrokerEvent::Shutdown);
                        break;
                    }
                    if pfds[1].revents != 0 {
                        break;
                    }
                }
            }
            unsafe {
                libc::close(stop_r);
            }
        });

        Some(Self {
            sig_r,
            sig_w,
            stop_w,
            old_term,
            old_int,
            thread: Some(handle),
        })
    }
}

#[cfg(unix)]
impl Drop for ShutdownSignalGuard {
    fn drop(&mut self) {
        unsafe {
            libc::sigaction(libc::SIGTERM, &self.old_term, std::ptr::null_mut());
            libc::sigaction(libc::SIGINT, &self.old_int, std::ptr::null_mut());
            // Closing stop_w wakes poll() via POLLHUP without risking SIGPIPE.
            libc::close(self.stop_w);
        }
        SIGNAL_WAKE_FD.store(-1, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        unsafe {
            libc::close(self.sig_r);
            libc::close(self.sig_w);
        }
    }
}

/// Event-driven stop pipe used to wake a `poll()`-based accept loop even if
/// the listening socket file has been unlinked.
#[cfg(unix)]
pub(crate) struct StopPipe {
    w: Option<libc::c_int>,
}

#[cfg(unix)]
impl StopPipe {
    pub(crate) fn new() -> io::Result<(libc::c_int, Self)> {
        let (r, w) = nonblock_cloexec_pipe()?;
        Ok((r, Self { w: Some(w) }))
    }

    pub(crate) fn signal(&mut self) {
        if let Some(w) = self.w.take() {
            // Closing the write end wakes poll() with POLLHUP without SIGPIPE.
            unsafe {
                libc::close(w);
            }
        }
    }
}

#[cfg(unix)]
impl Drop for StopPipe {
    fn drop(&mut self) {
        self.signal();
    }
}
