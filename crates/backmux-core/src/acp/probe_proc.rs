//! Isolated subprocess lifecycle for ACP sign-in probes.
//!
//! Sandboxed probes (`ProbeGuard::Sandboxed`) run inside Backmux's native
//! sandbox (matching a default ACP broker's isolation and policy). When the
//! sandbox is disabled or unavailable on the host kernel, fallback probes
//! (`ProbeGuard::Isolated`) run under a platform-isolated supervisor:
//! - Linux: `probe_proc_linux` (`PR_SET_PDEATHSIG(SIGTERM)` +
//!   `PR_SET_CHILD_SUBREAPER`).
//! - macOS/Unix: `probe_proc_unix` (`sysctl(KERN_PROC_ALL)` descendant sweep).

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::Duration;

#[cfg(target_os = "linux")]
#[path = "probe_proc_linux.rs"]
mod imp;
#[cfg(not(target_os = "linux"))]
#[path = "probe_proc_unix.rs"]
mod imp;

use crate::acp::pid_wait::wait_pid_status;
pub use imp::{spawn_probe, ProbeProcess};

/// Owned probe child process guard — either sandboxed or fallback isolated.
pub enum ProbeGuard {
    Isolated {
        _proc: ProbeProcess,
    },
    Sandboxed {
        pid: i32,
        _stderr: File,
        _life_fd: Option<File>,
    },
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        if let ProbeGuard::Sandboxed { pid, _life_fd, .. } = self {
            let p = *pid as libc::pid_t;
            if p > 0 {
                #[cfg(target_os = "macos")]
                {
                    imp::sweep_macos_tree(p);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    // Send SIGTERM (not SIGKILL) to the outer sandbox supervisor so it
                    // forwards SIGTERM to PID 1 (escalating after 1 s) and runs
                    // backmux_sandbox_home_cleanup before exiting.
                    unsafe {
                        libc::kill(p, libc::SIGTERM);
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
        }
    }
}

/// Spawns a probe adapter with isolated descendant cleanup.
pub fn spawn_isolated_probe(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
) -> io::Result<(ProbeGuard, File, File)> {
    let (proc, stdin, stdout) = spawn_probe(argv, env, cwd)?;
    Ok((ProbeGuard::Isolated { _proc: proc }, stdin, stdout))
}
