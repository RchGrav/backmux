//! Isolated subprocess lifecycle for ACP sign-in probes.
//!
//! Runs probe adapters under a platform-isolated supervisor so wrapper
//! grandchildren exit cleanly on timeout, cancellation, or drop:
//! - Linux: `probe_proc_linux` (`PR_SET_PDEATHSIG(SIGTERM)` +
//!   `PR_SET_CHILD_SUBREAPER`).
//! - macOS/Unix: `probe_proc_unix` (`libproc` descendant sweep).

use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(target_os = "linux")]
#[path = "probe_proc_linux.rs"]
mod imp;
#[cfg(not(target_os = "linux"))]
#[path = "probe_proc_unix.rs"]
mod imp;

pub use imp::{spawn_probe, ProbeProcess};

/// Owned probe child process guard.
pub struct ProbeGuard {
    _proc: ProbeProcess,
}

/// Spawns a probe adapter with isolated descendant cleanup.
pub fn spawn_isolated_probe(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    provider: bool,
) -> io::Result<(ProbeGuard, File, File)> {
    let (proc, stdin, stdout) = spawn_probe(argv, env, cwd, provider)?;
    Ok((ProbeGuard { _proc: proc }, stdin, stdout))
}
