//! Isolated subprocess lifecycle for ACP sign-in probes.
//!
//! Sandboxed probes (`ProbeGuard::Sandboxed`) run inside Backmux's native
//! sandbox (matching a default ACP broker's isolation and policy) and fail
//! closed when sandboxing is unavailable. Unsandboxed probes
//! (`ProbeGuard::Isolated`) run ONLY when the active policy explicitly sets
//! `sandbox off` or `--no-sandbox` was chosen (or in unit tests), under a
//! platform-isolated supervisor:
//! - Linux: `probe_proc_linux` (`PR_SET_PDEATHSIG(SIGTERM)` +
//!   `PR_SET_CHILD_SUBREAPER`).
//! - macOS/Unix: `probe_proc_unix` (`libproc` descendant sweep).

use std::fs::File;
use std::io;
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::Path;
use std::thread::{self, JoinHandle};
#[cfg(not(target_os = "macos"))]
use std::time::Duration;

#[cfg(target_os = "linux")]
#[path = "probe_proc_linux.rs"]
mod imp;
#[cfg(not(target_os = "linux"))]
#[path = "probe_proc_unix.rs"]
mod imp;

#[cfg(not(target_os = "macos"))]
use crate::acp::pid_wait::wait_pid_status;
use crate::acp::probe_io::{pipe_cloexec, set_nonblock};
pub use imp::{spawn_probe, ProbeProcess};

/// Owned probe child process guard — either sandboxed or explicitly unsandboxed.
pub enum ProbeGuard {
    Isolated {
        _proc: ProbeProcess,
    },
    Sandboxed {
        pid: i32,
        stderr_stop_fd: RawFd,
        stderr_drain: Option<JoinHandle<()>>,
        _life_fd: Option<File>,
    },
}

impl ProbeGuard {
    /// Wraps a sandboxed probe child and drains its `stderr` pipe on a small
    /// event-driven background thread (`poll` over `[stderr_fd, stop_r]`).
    /// Closing `stderr_stop_fd` on drop wakes the thread immediately even if a
    /// reparented grandchild keeps stderr open, so `drop` never hangs.
    pub fn sandboxed(pid: i32, stderr: File, life_fd: Option<File>) -> Self {
        let Ok([stop_r, stop_w]) = pipe_cloexec() else {
            // Still drain stderr to EOF so the adapter does not hit EPIPE/SIGPIPE,
            // without storing the JoinHandle so Drop cannot block.
            let _ = thread::Builder::new()
                .name("probe-stderr".into())
                .spawn(move || {
                    let mut err = stderr;
                    let _ = io::copy(&mut err, &mut io::sink());
                });
            return Self::Sandboxed {
                pid,
                stderr_stop_fd: -1,
                stderr_drain: None,
                _life_fd: life_fd,
            };
        };
        set_nonblock(stderr.as_raw_fd());
        set_nonblock(stop_r);
        let stderr_drain = thread::Builder::new()
            .name("probe-stderr".into())
            .spawn(move || {
                let err_fd = stderr.as_raw_fd();
                let mut buf = [0u8; 4096];
                loop {
                    let mut pfds = [
                        libc::pollfd {
                            fd: err_fd,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: stop_r,
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
                    if rc < 0 {
                        if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                            continue;
                        }
                        break;
                    }
                    if pfds[1].revents != 0 {
                        break;
                    }
                    if pfds[0].revents != 0 {
                        let n = unsafe { libc::read(err_fd, buf.as_mut_ptr().cast(), buf.len()) };
                        if n == 0 {
                            break;
                        }
                        if n < 0 {
                            let e = io::Error::last_os_error().raw_os_error();
                            if e != Some(libc::EAGAIN)
                                && e != Some(libc::EWOULDBLOCK)
                                && e != Some(libc::EINTR)
                            {
                                break;
                            }
                        }
                    }
                }
                unsafe {
                    libc::close(stop_r);
                }
                drop(stderr);
            })
            .ok();
        let stderr_stop_fd = if stderr_drain.is_some() {
            stop_w
        } else {
            unsafe {
                libc::close(stop_r);
                libc::close(stop_w);
            }
            -1
        };
        Self::Sandboxed {
            pid,
            stderr_stop_fd,
            stderr_drain,
            _life_fd: life_fd,
        }
    }
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let ProbeGuard::Sandboxed {
            pid,
            stderr_stop_fd,
            stderr_drain,
            _life_fd,
        } = self
        {
            let p = *pid as libc::pid_t;
            if p > 0 {
                #[cfg(target_os = "macos")]
                {
                    imp::sweep_macos_tree(p, true);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    // Send SIGUSR2 (the outer supervisor's dedicated probe/parent-death
                    // signal) so it forwards SIGTERM, escalates after 1 s if needed, and
                    // runs backmux_sandbox_home_cleanup before exiting.
                    unsafe {
                        libc::kill(p, libc::SIGUSR2);
                    }
                    let (code, sig) = wait_pid_status(p, Duration::from_millis(2500));
                    if code.is_none() && sig.is_none() {
                        unsafe {
                            libc::kill(p, libc::SIGKILL);
                        }
                        let mut status: libc::c_int = 0;
                        loop {
                            let rc = unsafe { libc::waitpid(p, &mut status, 0) };
                            if rc < 0
                                && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR)
                            {
                                continue;
                            }
                            break;
                        }
                    }
                }
                *pid = -1;
            }
            *_life_fd = None;
            if *stderr_stop_fd >= 0 {
                let b: u8 = 1;
                unsafe {
                    let _ = libc::write(*stderr_stop_fd, (&b as *const u8).cast(), 1);
                    libc::close(*stderr_stop_fd);
                }
                *stderr_stop_fd = -1;
            }
            if let Some(handle) = stderr_drain.take() {
                let _ = handle.join();
            }
        }
    }
}

/// Spawns an unsandboxed probe adapter with isolated descendant cleanup.
pub fn spawn_isolated_probe(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
) -> io::Result<(ProbeGuard, File, File)> {
    let (proc, stdin, stdout) = spawn_probe(argv, env, cwd)?;
    Ok((ProbeGuard::Isolated { _proc: proc }, stdin, stdout))
}
