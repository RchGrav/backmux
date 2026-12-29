//! Safe verification and migration of legacy pre-`9d44ce07` detached `backmux web` daemons.
//!
//! Releases prior to `9d44ce07` (`backmux web start`) spawned a detached process-group leader
//! (`PGID == pid`, `PPID == 1`) redirecting `fd 1` and `fd 2` to `<store>/web/server.log` and
//! writing `<store>/web/status.json` with `execution: None`.
//!
//! By contrast, an external foreground listener (`backmux web --http-only ...`) belongs to its
//! invoking caller (`PPID != 1`, `PGID != pid`, caller-owned stdio) and MUST NOT be signaled.
//! Requiring all four kernel invariants (`PPID == 1`, `PGID == pid`, executable name `backmux`,
//! and `fd 1`/`fd 2` bound to `<store>/web/server.log`'s exact `(dev, ino)`) cleanly migrates
//! legacy detached `backmux web` daemons without ever signaling foreground or unrelated PIDs.
use super::acme::write_atomic_private;
use super::state::{pid_alive, read_live_status, status_path, WebStatusFile};
use crate::executable::strip_linux_deleted_suffix;
use std::path::Path;
use std::time::Duration;

#[cfg(target_os = "linux")]
fn process_ppid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = stat.rsplit_once(')')?.1;
    after.split_whitespace().nth(1)?.parse::<u32>().ok()
}

#[cfg(target_os = "macos")]
fn process_ppid(pid: u32) -> Option<u32> {
    const PROC_PIDTBSDINFO: libc::c_int = 3;
    const PROC_BSDINFO_SIZE: usize = 136;
    const PBI_PPID_OFFSET: usize = 16;
    extern "C" {
        fn proc_pidinfo(
            pid: libc::c_int,
            flavor: libc::c_int,
            arg: u64,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }
    let mut buf = [0u8; PROC_BSDINFO_SIZE];
    let n = unsafe {
        proc_pidinfo(
            pid as libc::c_int,
            PROC_PIDTBSDINFO,
            0,
            buf.as_mut_ptr().cast(),
            PROC_BSDINFO_SIZE as libc::c_int,
        )
    };
    if n < (PBI_PPID_OFFSET + 4) as libc::c_int {
        return None;
    }
    let ppid = u32::from_ne_bytes([
        buf[PBI_PPID_OFFSET],
        buf[PBI_PPID_OFFSET + 1],
        buf[PBI_PPID_OFFSET + 2],
        buf[PBI_PPID_OFFSET + 3],
    ]);
    (ppid > 0).then_some(ppid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_ppid(_pid: u32) -> Option<u32> {
    None
}

#[cfg(target_os = "linux")]
fn process_exe_is_backmux(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .map(|p| strip_linux_deleted_suffix(&p))
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .is_some_and(|name| name == "backmux" || name.starts_with("backmux-"))
}

#[cfg(target_os = "macos")]
fn process_exe_is_backmux(pid: u32) -> bool {
    extern "C" {
        fn proc_pidpath(
            pid: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: u32,
        ) -> libc::c_int;
    }
    let mut buf = [0u8; 4096];
    let n = unsafe { proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return false;
    }
    let _ = strip_linux_deleted_suffix(Path::new(""));
    let path_str = String::from_utf8_lossy(&buf[..n as usize]);
    Path::new(path_str.as_ref())
        .file_name()
        .map(|f| f.to_string_lossy())
        .is_some_and(|name| name == "backmux" || name.starts_with("backmux-"))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_exe_is_backmux(_pid: u32) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn fd_matches_file(pid: u32, fd: libc::c_int, dev: u64, ino: u64) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(format!("/proc/{pid}/fd/{fd}"))
        .ok()
        .is_some_and(|md| md.dev() == dev && md.ino() == ino)
}

#[cfg(target_os = "macos")]
fn fd_matches_file(pid: u32, fd: libc::c_int, dev: u64, ino: u64) -> bool {
    // `<sys/proc_info.h>`: `PROC_PIDFDVNODEINFO == 1`, `sizeof(vnode_fdinfo) == 176`,
    // `pvi.vi_stat.vst_dev` (`uint32_t`) at offset 24, `pvi.vi_stat.vst_ino` (`uint64_t`) at 32.
    const PROC_PIDFDVNODEINFO: libc::c_int = 1;
    const VNODE_FDINFO_SIZE: usize = 176;
    const VST_DEV_OFFSET: usize = 24;
    const VST_INO_OFFSET: usize = 32;
    extern "C" {
        fn proc_pidfdinfo(
            pid: libc::c_int,
            fd: libc::c_int,
            flavor: libc::c_int,
            buffer: *mut libc::c_void,
            buffersize: libc::c_int,
        ) -> libc::c_int;
    }
    let mut buf = [0u8; VNODE_FDINFO_SIZE];
    let n = unsafe {
        proc_pidfdinfo(
            pid as libc::c_int,
            fd,
            PROC_PIDFDVNODEINFO,
            buf.as_mut_ptr().cast(),
            VNODE_FDINFO_SIZE as libc::c_int,
        )
    };
    if n < (VST_INO_OFFSET + 8) as libc::c_int {
        return false;
    }
    let fd_dev = u32::from_ne_bytes([
        buf[VST_DEV_OFFSET],
        buf[VST_DEV_OFFSET + 1],
        buf[VST_DEV_OFFSET + 2],
        buf[VST_DEV_OFFSET + 3],
    ]) as u64;
    let fd_ino = u64::from_ne_bytes([
        buf[VST_INO_OFFSET],
        buf[VST_INO_OFFSET + 1],
        buf[VST_INO_OFFSET + 2],
        buf[VST_INO_OFFSET + 3],
        buf[VST_INO_OFFSET + 4],
        buf[VST_INO_OFFSET + 5],
        buf[VST_INO_OFFSET + 6],
        buf[VST_INO_OFFSET + 7],
    ]);
    fd_dev == dev && fd_ino == ino
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn fd_matches_file(_pid: u32, _fd: libc::c_int, _dev: u64, _ino: u64) -> bool {
    false
}

/// Returns `Some(pid)` iff `status` describes a live pre-`9d44ce07` detached `backmux web start`
/// daemon writing its stdout/stderr to `<store>/web/server.log`.
pub(super) fn detect_legacy_detached_web_daemon(
    store: &Path,
    status: &WebStatusFile,
) -> Option<u32> {
    if !status.running || status.execution.is_some() {
        return None;
    }
    let pid = status
        .pid
        .filter(|&p| p > 1 && p <= i32::MAX as u32 && pid_alive(p))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let p = pid as libc::pid_t;
        if unsafe { libc::getpgid(p) } != p {
            return None;
        }
        if process_ppid(pid) != Some(1) {
            return None;
        }
        if !process_exe_is_backmux(pid) {
            return None;
        }
        let log_md = std::fs::metadata(store.join("web").join("server.log")).ok()?;
        if !log_md.is_file() {
            return None;
        }
        let (dev, ino) = (log_md.dev(), log_md.ino());
        if !fd_matches_file(pid, 1, dev, ino) && !fd_matches_file(pid, 2, dev, ino) {
            return None;
        }
        return Some(pid);
    }
    #[cfg(not(unix))]
    {
        let _ = (store, pid);
        None
    }
}

/// Gracefully stop a verified pre-`9d44ce07` detached `backmux web` daemon using kernel
/// process-exit notifications (`EVFILT_PROC` / `pidfd`), then persist `running = false`.
pub(super) fn stop_legacy_detached_web_daemon(
    store: &Path,
    pid: u32,
) -> Result<WebStatusFile, String> {
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        if rc != 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            return Err(format!("Cannot stop legacy web daemon (pid {pid})."));
        }
        if !crate::util::pid_wait::wait_pid_exit(pid, Duration::from_secs(5)) {
            return Err(format!(
                "Legacy web daemon (pid {pid}) did not exit after SIGTERM."
            ));
        }
    }
    let mut final_st = read_live_status(store);
    final_st.running = false;
    if let Ok(bytes) = serde_json::to_vec_pretty(&final_st) {
        let _ = write_atomic_private(&status_path(store), &bytes);
    }
    Ok(final_st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_current_foreground_process_and_missing_log() {
        let dir = tempfile::tempdir().unwrap();
        let st = WebStatusFile {
            running: true,
            execution: None,
            pid: Some(std::process::id()),
            ..Default::default()
        };
        // Current test runner has PPID != 1 and no `<store>/web/server.log`.
        assert_eq!(detect_legacy_detached_web_daemon(dir.path(), &st), None);
    }
}
