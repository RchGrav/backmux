//! Event-driven binary-upgrade rollover and detached self-restart isolation for `backmux-web`.
//!
//! Watches the installed executable's parent directory via OS `DirWatcher` (`EVFILT_VNODE` on
//! macOS, `inotify` on Linux — zero polling) so replacing `~/.local/bin/backmux` atomically
//! triggers a preflighted, detached `backmux web restart` through Backmux's process manager.
use super::state::{StatusTracker, WebStatusFile};
use crate::events::DirWatcher;
use crate::executable::{
    detect_replaced_on_disk, stat_executable_path, startup_binary_fingerprint,
};
use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::unix::AsyncFd;
use tokio::sync::watch;

const DETACHED_ENV: &str = "BACKMUX_DETACHED_RESTART";
const WAIT_CALLER_ENV: &str = "BACKMUX_WAIT_CALLER_PID";
const DISABLE_AUTO_ROLLOVER_ENV: &str = "BACKMUX_NO_AUTO_ROLLOVER";

struct UpgradeWatcherFd(DirWatcher);

impl AsRawFd for UpgradeWatcherFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.fd()
    }
}

/// Verify a newly installed `backmux` binary on disk is executable and passes `--version`
/// before tearing down the currently running `backmux-web` listener.
pub(super) fn preflight_new_binary(exe: &Path) -> bool {
    if stat_executable_path(exe).is_none() {
        return false;
    }
    Command::new(exe)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|st| st.success())
}

/// If a detached restart helper was asked to wait for its spawning child (`peer exec` / HTTP
/// caller) to flush and exit before stopping `backmux-web`, wait event-driven via `pidfd`/`kqueue`.
pub(super) fn maybe_wait_for_caller_exit() {
    #[cfg(unix)]
    if let Some(pid) = std::env::var(WAIT_CALLER_ENV)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&p| p > 1 && p != std::process::id())
    {
        let _ = crate::util::pid_wait::wait_pid_exit(pid, Duration::from_secs(3));
    }
}

/// Returns `true` when the current process is `backmux-web` itself, descends from it (e.g.
/// `backmux peer exec`), or shares its Unix process group — so an in-process `stop_service`
/// would send `SIGTERM` to our own process/group mid-restart.
pub(super) fn should_detach_self_restart(live: &WebStatusFile) -> bool {
    if std::env::var_os(DETACHED_ENV).is_some() || !live.running {
        return false;
    }
    let Some(web_pid) = live.pid.filter(|&p| p > 0) else {
        return false;
    };
    let my_pid = std::process::id();
    if my_pid == web_pid || crate::vault::dotenv::is_descendant_of(my_pid, web_pid) {
        return true;
    }
    #[cfg(unix)]
    {
        let my_pgid = unsafe { libc::getpgid(0) };
        let web_pgid = unsafe { libc::getpgid(web_pid as libc::pid_t) };
        if my_pgid > 0 && my_pgid == web_pgid {
            return true;
        }
    }
    false
}

/// Spawn `<exe> web restart` in a new session (`setsid`) detached from `backmux-web`'s
/// process group and descriptors, preserving the target store directory.
pub(super) fn spawn_detached_web_restart(
    exe: &Path,
    store_dir: &Path,
    project_root: Option<&Path>,
    wait_caller_pid: Option<u32>,
) -> Result<(), String> {
    let mut cmd = Command::new(exe);
    cmd.args(["web", "restart"])
        .env_remove("BACKMUX_ID")
        .env(DETACHED_ENV, "1")
        .env("BACKMUX_STORE", store_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if store_dir.file_name().and_then(|s| s.to_str()) == Some("backmux") {
        if let Some(xdg) = store_dir.parent() {
            cmd.env("XDG_STATE_HOME", xdg);
        }
    }
    if let Some(pid) = wait_caller_pid {
        cmd.env(WAIT_CALLER_ENV, pid.to_string());
    } else {
        cmd.env_remove(WAIT_CALLER_ENV);
    }
    if let Some(dir) = project_root.filter(|p| p.is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid()` is async-signal-safe between `fork` and `exec`.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn detached web restart helper: {e}"))?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Detect whether an already-running managed `backmux-web` service is executing an older
/// binary image at the same canonical install path as `invoking_exe`.
pub(super) fn is_running_stale_managed_binary(
    current: &WebStatusFile,
    invoking_exe: &Path,
    saved_argv_prog: Option<&str>,
) -> bool {
    if !current.running || current.execution.is_none() {
        return false;
    }
    let Some(inv) = stat_executable_path(invoking_exe) else {
        return false;
    };
    if let (Some(path_str), Some(dev), Some(ino)) =
        (current.exe_path.as_deref(), current.exe_dev, current.exe_ino)
    {
        let cur_path = std::fs::canonicalize(path_str).unwrap_or_else(|_| PathBuf::from(path_str));
        if cur_path == inv.path && (dev != inv.dev || ino != inv.ino) {
            return true;
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(pid) = current.pid {
        let proc_exe = format!("/proc/{pid}/exe");
        if let Ok(link) = std::fs::read_link(&proc_exe) {
            let deleted = link.to_string_lossy().ends_with(" (deleted)");
            let clean = crate::executable::strip_linux_deleted_suffix(&link);
            let cur_path = std::fs::canonicalize(&clean).unwrap_or(clean);
            if cur_path == inv.path {
                if deleted {
                    return true;
                }
                if let Ok(md) = std::fs::metadata(&proc_exe) {
                    use std::os::unix::fs::MetadataExt;
                    if md.dev() != inv.dev || md.ino() != inv.ino {
                        return true;
                    }
                }
            }
        }
    }
    // Pre-fingerprint status.json fallback (e.g. upgrading from an earlier 0.7.2 build):
    if current.exe_ino.is_none() && current.updated_unix > 0 {
        if let Some(prog) = saved_argv_prog {
            let prog_path = std::fs::canonicalize(prog).unwrap_or_else(|_| PathBuf::from(prog));
            if prog_path == inv.path && inv.ctime > current.updated_unix {
                return true;
            }
        }
    }
    false
}

/// Spawn a zero-polling `DirWatcher` task inside `backmux web --managed` that watches the
/// startup executable's parent directory and automatically rolls `backmux-web` onto the new
/// binary whenever an atomic install/upgrade replaces it on disk.
pub(super) fn spawn_binary_upgrade_watcher(
    store_dir: PathBuf,
    project_root: PathBuf,
    tracker: Arc<StatusTracker>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    if std::env::var_os(DISABLE_AUTO_ROLLOVER_ENV).is_some() {
        return None;
    }
    let startup = startup_binary_fingerprint()?.clone();
    let bin_dir = startup.path.parent()?.to_path_buf();
    let web_dir = store_dir.join("web");
    let _ = std::fs::create_dir_all(&web_dir);
    // Register OS directory watches BEFORE checking `detect_replaced_on_disk` so an upgrade
    // landing during server startup is never missed.
    let mut watcher = DirWatcher::new();
    let dirs: BTreeSet<PathBuf> = [bin_dir, web_dir].into_iter().collect();
    if watcher.sync_dirs(&dirs).is_empty() || watcher.fd() < 0 {
        return None;
    }
    watcher.sync_files(&[startup.path.as_path()]);
    // SAFETY: `UpgradeWatcherFd` owns `DirWatcher`, keeping its descriptor valid for `AsyncFd`.
    let mut afd = unsafe {
        AsyncFd::register_with_interest(UpgradeWatcherFd(watcher), tokio::io::Interest::READABLE)
    }
    .ok()?;

    Some(tokio::spawn(async move {
        loop {
            // Re-arm child-vnode watch on macOS whenever `install -m 0755` unlinks and recreates
            // the binary at mode `0600` before copying and calling `fchmod(0755)` (`NOTE_ATTRIB`).
            afd.get_mut().0.sync_files(&[startup.path.as_path()]);
            if tracker.snapshot().running {
                if let Some(replaced) = detect_replaced_on_disk(&startup) {
                    let new_exe = replaced.path;
                    let store = store_dir.clone();
                    let proj = project_root.clone();
                    let rolled = tokio::task::spawn_blocking(move || {
                        if !preflight_new_binary(&new_exe) {
                            return false;
                        }
                        eprintln!(
                            "backmux web: executable updated on disk; rolling service onto {}",
                            new_exe.display()
                        );
                        spawn_detached_web_restart(&new_exe, &store, Some(&proj), None).is_ok()
                    })
                    .await
                    .unwrap_or(false);
                    if rolled {
                        break;
                    }
                }
            }
            tokio::select! {
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                ready = afd.readable_mut() => {
                    match ready {
                        Ok(mut guard) => {
                            let _ = guard.get_inner_mut().0.drain();
                            guard.clear_ready();
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ExecutionRef, ProcessRef, StoreRef};

    fn sample_execution() -> ExecutionRef {
        serde_json::from_value(serde_json::json!({
            "store": "0123456789abcdef",
            "process": "abcdef012345",
            "id": "11112222333344445555666677778888"
        }))
        .unwrap()
    }

    #[cfg(unix)]
    #[test]
    fn stale_managed_binary_detected_only_for_matching_install_path() {
        use std::os::unix::fs::PermissionsExt;
        let _ = (
            std::mem::size_of::<ProcessRef>(),
            std::mem::size_of::<StoreRef>(),
        );
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("backmux");
        std::fs::write(&bin, b"#!/bin/sh\n[ \"$1\" = \"--version\" ] && exit 0\nexit 1\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(preflight_new_binary(&bin));

        let fp = stat_executable_path(&bin).unwrap();
        let mut st = WebStatusFile {
            running: true,
            execution: Some(sample_execution()),
            exe_path: Some(fp.path.display().to_string()),
            exe_dev: Some(fp.dev),
            exe_ino: Some(fp.ino),
            ..Default::default()
        };
        assert!(!is_running_stale_managed_binary(&st, &bin, None));

        // Simulate previous inode at the same install path -> stale!
        st.exe_ino = Some(fp.ino.wrapping_add(1));
        assert!(is_running_stale_managed_binary(&st, &bin, None));

        // Different install path (e.g. separate build checkout) -> do not clobber automatically.
        let other = dir.path().join("other-backmux");
        std::fs::write(&other, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!is_running_stale_managed_binary(&st, &other, None));
    }

    #[test]
    fn self_restart_detaches_when_called_from_web_pid_or_parent() {
        let self_live = WebStatusFile {
            running: true,
            pid: Some(std::process::id()),
            ..Default::default()
        };
        assert!(should_detach_self_restart(&self_live));

        #[cfg(unix)]
        {
            let ppid = std::os::unix::process::parent_id();
            if ppid > 1 {
                let parent_live = WebStatusFile {
                    running: true,
                    pid: Some(ppid),
                    ..Default::default()
                };
                assert!(should_detach_self_restart(&parent_live));
            }
        }

        let stopped = WebStatusFile {
            running: false,
            pid: Some(std::process::id()),
            ..Default::default()
        };
        assert!(!should_detach_self_restart(&stopped));
    }
}
