//! Invoke a separate Backmux process for launches and legacy CLI operations.
use std::{
    path::Path,
    process::{Command, Stdio},
};

// A direct child can execute this interface's image even after an install
// unlinks it. Never pass /proc/self/exe to another program as a command path.
#[cfg(target_os = "linux")]
pub(crate) fn resolve_unchanged_self_exe() -> Result<std::path::PathBuf, String> {
    Ok("/proc/self/exe".into())
}

#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone)]
struct StartupSelfBin {
    path: std::path::PathBuf,
    dev: u64,
    ino: u64,
    size: u64,
    ctime: i64,
    ctime_nsec: i64,
}

#[cfg(not(target_os = "linux"))]
static STARTUP_SELF_BIN: std::sync::OnceLock<Option<StartupSelfBin>> = std::sync::OnceLock::new();

#[cfg(all(unix, not(target_os = "linux")))]
fn stat_self_bin(path: &Path) -> Option<StartupSelfBin> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::metadata(path).ok()?;
    Some(StartupSelfBin {
        path: path.to_path_buf(),
        dev: md.dev(),
        ino: md.ino(),
        size: md.size(),
        ctime: md.ctime(),
        ctime_nsec: md.ctime_nsec(),
    })
}

#[cfg(not(unix))]
fn stat_self_bin(_path: &Path) -> Option<StartupSelfBin> {
    None
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn capture_startup_self_bin() {
    let _ = STARTUP_SELF_BIN.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        stat_self_bin(&exe)
    });
}

#[cfg(not(target_os = "linux"))]
fn check_self_binary_unchanged() -> Result<(), String> {
    capture_startup_self_bin();
    let Some(Some(orig)) = STARTUP_SELF_BIN.get() else {
        return Ok(());
    };
    let unchanged = stat_self_bin(&orig.path).is_some_and(|cur| {
        cur.dev == orig.dev
            && cur.ino == orig.ino
            && cur.size == orig.size
            && cur.ctime == orig.ctime
            && cur.ctime_nsec == orig.ctime_nsec
    });
    if !unchanged {
        return Err("The Backmux executable changed. Restart Backmux.".to_string());
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn resolve_unchanged_self_exe() -> Result<std::path::PathBuf, String> {
    check_self_binary_unchanged()?;
    std::env::current_exe().map_err(|e| format!("cannot find backmux: {e}"))
}

/// Runs `backmux <args>` in `cwd` and returns its standard output, or the
/// first line of its standard error (or exit signal/code) on failure.
pub(crate) fn backmux_output(args: &[&str], cwd: &Path) -> Result<String, String> {
    let exe = resolve_unchanged_self_exe()?;
    let out = Command::new(exe)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run backmux {}: {e}", args[0]))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let first = err.lines().next().unwrap_or("").trim();
    if !first.is_empty() {
        return Err(first
            .strip_prefix("backmux: error: ")
            .unwrap_or(first)
            .to_string());
    }
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&out.status) {
        return Err(format!("backmux {} was killed by signal {sig}", args[0]));
    }
    if let Some(code) = out.status.code() {
        return Err(format!("backmux {} exited with code {code}", args[0]));
    }
    Err(format!("backmux {} failed", args[0]))
}
