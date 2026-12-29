//! Startup binary fingerprinting and upgrade-safe executable path resolution.
//!
//! On Linux, `readlink("/proc/self/exe")` appends `" (deleted)"` after an atomic
//! install unlinks the running binary's original inode. On macOS, a running
//! process's `current_exe()` path stays stable while its on-disk `(dev, ino)`
//! changes. Capturing the startup fingerprint once at process entry lets callers:
//! 1. Always resolve the valid on-disk installed `backmux` path (`resolve_installed_self_exe`)
//!    without leaking `" (deleted)"` into child commands, MCP configs, or service records.
//! 2. Event-driven detect when the on-disk binary has been replaced (`is_self_binary_replaced`)
//!    so long-lived managed services (`backmux-web`) roll onto the updated binary automatically.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BinaryFingerprint {
    /// Canonical on-disk install path (never `/proc/self/exe` and never ending in `" (deleted)"`).
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub ctime: i64,
    pub ctime_nsec: i64,
}

static STARTUP_SELF_BIN: OnceLock<Option<BinaryFingerprint>> = OnceLock::new();

/// Strip Linux's kernel-appended `" (deleted)"` suffix from `/proc/<pid>/exe` targets.
pub fn strip_linux_deleted_suffix(path: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let bytes = path.as_os_str().as_bytes();
        if let Some(stripped) = bytes.strip_suffix(b" (deleted)") {
            if !stripped.is_empty() {
                return PathBuf::from(std::ffi::OsString::from_vec(stripped.to_vec()));
            }
        }
    }
    path.to_path_buf()
}

#[cfg(unix)]
fn fingerprint_from_metadata(path: PathBuf, md: &std::fs::Metadata) -> BinaryFingerprint {
    use std::os::unix::fs::MetadataExt;
    BinaryFingerprint {
        path,
        dev: md.dev(),
        ino: md.ino(),
        size: md.size(),
        ctime: md.ctime(),
        ctime_nsec: md.ctime_nsec(),
    }
}

#[cfg(not(unix))]
fn fingerprint_from_metadata(path: PathBuf, md: &std::fs::Metadata) -> BinaryFingerprint {
    BinaryFingerprint {
        path,
        dev: 0,
        ino: 0,
        size: md.len(),
        ctime: 0,
        ctime_nsec: 0,
    }
}

/// Stat an on-disk path and verify it is an existing, executable regular file.
pub fn stat_executable_path(path: &Path) -> Option<BinaryFingerprint> {
    let clean = strip_linux_deleted_suffix(path);
    let md = std::fs::metadata(&clean).ok()?;
    if !md.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (md.permissions().mode() & 0o111) == 0 {
            return None;
        }
    }
    let canonical = std::fs::canonicalize(&clean).unwrap_or(clean);
    Some(fingerprint_from_metadata(canonical, &md))
}

fn compute_startup_fingerprint() -> Option<BinaryFingerprint> {
    let raw = std::env::current_exe().ok()?;
    let clean = strip_linux_deleted_suffix(&raw);
    let canonical = std::fs::canonicalize(&clean).unwrap_or(clean);
    // On Linux, `stat("/proc/self/exe")` inspects the kernel's pinned in-memory
    // executable inode even if the on-disk path was already replaced before capture.
    #[cfg(target_os = "linux")]
    if let Ok(proc_md) = std::fs::metadata("/proc/self/exe") {
        if proc_md.is_file() {
            return Some(fingerprint_from_metadata(canonical, &proc_md));
        }
    }
    let md = std::fs::metadata(&canonical).ok()?;
    if !md.is_file() {
        return None;
    }
    Some(fingerprint_from_metadata(canonical, &md))
}

/// Record this process's startup executable path and inode metadata at entry.
pub fn capture_startup_self_bin() {
    let _ = STARTUP_SELF_BIN.get_or_init(compute_startup_fingerprint);
}

/// Return the startup binary fingerprint captured for this running process.
pub fn startup_binary_fingerprint() -> Option<&'static BinaryFingerprint> {
    capture_startup_self_bin();
    STARTUP_SELF_BIN.get().and_then(Option::as_ref)
}

/// Pure comparison helper: returns `Some(new_on_disk_fingerprint)` when `startup.path`
/// now points to a valid executable on disk with different inode/timestamp/size metadata.
pub fn detect_replaced_on_disk(startup: &BinaryFingerprint) -> Option<BinaryFingerprint> {
    let cur = stat_executable_path(&startup.path)?;
    let same = cur.dev == startup.dev
        && cur.ino == startup.ino
        && cur.size == startup.size
        && cur.ctime == startup.ctime
        && cur.ctime_nsec == startup.ctime_nsec;
    (!same).then_some(cur)
}

/// Returns `Some(new_on_disk_fingerprint)` if this running process's executable
/// has been replaced on disk by a newer/different binary image.
pub fn is_self_binary_replaced() -> Option<BinaryFingerprint> {
    startup_binary_fingerprint().and_then(detect_replaced_on_disk)
}

/// Resolve the valid, existing on-disk `backmux` executable path for spawning
/// services, panes, MCP servers, and CLI helpers across binary upgrades.
pub fn resolve_installed_self_exe() -> Result<PathBuf, String> {
    if let Some(orig) = startup_binary_fingerprint() {
        if let Some(cur) = stat_executable_path(&orig.path) {
            return Ok(cur.path);
        }
    }
    let raw = std::env::current_exe().map_err(|e| format!("cannot find backmux: {e}"))?;
    let clean = strip_linux_deleted_suffix(&raw);
    if let Some(cur) = stat_executable_path(&clean) {
        return Ok(cur.path);
    }
    Err(format!(
        "Backmux executable is not present on disk at {}.",
        clean.display()
    ))
}

/// Require that the on-disk binary still matches this process's startup image.
#[allow(dead_code)]
pub(crate) fn resolve_unchanged_self_exe() -> Result<PathBuf, String> {
    if is_self_binary_replaced().is_some() {
        return Err("The Backmux executable changed. Restart Backmux.".to_string());
    }
    resolve_installed_self_exe()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_linux_deleted_suffix_cleanly() {
        assert_eq!(
            strip_linux_deleted_suffix(Path::new("/home/rich/.local/bin/backmux (deleted)")),
            PathBuf::from("/home/rich/.local/bin/backmux")
        );
        assert_eq!(
            strip_linux_deleted_suffix(Path::new("/Users/rich/.local/bin/backmux")),
            PathBuf::from("/Users/rich/.local/bin/backmux")
        );
        assert_eq!(
            strip_linux_deleted_suffix(Path::new(" (deleted)")),
            PathBuf::from(" (deleted)")
        );
    }

    #[cfg(unix)]
    #[test]
    fn detects_atomic_binary_replacement_and_ignores_non_executable_staging() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("backmux");
        std::fs::write(&bin, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let initial = stat_executable_path(&bin).expect("executable stat");
        assert_eq!(detect_replaced_on_disk(&initial), None);

        // Non-executable file replacement is ignored until executable bit is present.
        let stage_noexec = dir.path().join("backmux.noexec");
        std::fs::write(&stage_noexec, b"#!/bin/sh\necho v2\n").unwrap();
        std::fs::set_permissions(&stage_noexec, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::rename(&stage_noexec, &bin).unwrap();
        assert_eq!(stat_executable_path(&bin), None);
        assert_eq!(detect_replaced_on_disk(&initial), None);

        // Atomic rename of an executable replacement triggers replacement detection.
        let stage_exec = dir.path().join("backmux.new");
        std::fs::write(&stage_exec, b"#!/bin/sh\necho v2-ready\n").unwrap();
        std::fs::set_permissions(&stage_exec, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&stage_exec, &bin).unwrap();

        let replaced = detect_replaced_on_disk(&initial).expect("must detect atomic upgrade");
        assert_eq!(replaced.path, initial.path);
        assert!(replaced.ino != initial.ino || replaced.size != initial.size);
    }

    #[test]
    fn resolves_current_test_runner_executable() {
        let exe = resolve_installed_self_exe().expect("test runner exe must resolve");
        assert!(exe.is_file());
        assert!(!exe.to_string_lossy().ends_with(" (deleted)"));
    }
}
