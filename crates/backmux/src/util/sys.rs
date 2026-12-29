//! System helpers: home resolution, binary path, timestamps, message IDs,
//! safe Unix socket bind/connect, and remote relay command building.
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(not(target_os = "linux"))]
use std::sync::Mutex;

pub(crate) const DIRECT_SUN_PATH_MAX: usize = 96;
#[cfg(not(target_os = "linux"))]
static BIND_LOCK: Mutex<()> = Mutex::new(());

pub fn resolve_home_dir() -> Result<PathBuf, String> {
    let env_home = std::env::var_os("HOME");
    resolve_home_from(env_home.as_deref(), || {
        passwd_home_for_uid(unsafe { libc::geteuid() })
    })
}

pub fn resolve_home_from(
    env_home: Option<&OsStr>,
    passwd_fallback: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(raw) = env_home {
        if raw.is_empty() {
            return Err("HOME must not be empty.".into());
        }
        let p = PathBuf::from(raw);
        if !p.is_absolute() {
            return Err(format!("HOME must be an absolute path: {}", p.display()));
        }
        return Ok(p);
    }
    match passwd_fallback() {
        Some(p) if !p.as_os_str().is_empty() && p.is_absolute() => Ok(p),
        _ => Err("Cannot determine an absolute home directory (HOME is unset).".into()),
    }
}

fn passwd_home_for_uid(uid: libc::uid_t) -> Option<PathBuf> {
    let mut buf_len = match unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) } {
        n if n > 0 => n as usize,
        _ => 16_384,
    };
    for _ in 0..4 {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buf = vec![0u8; buf_len];
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut res,
            )
        };
        if rc == libc::ERANGE {
            buf_len = buf_len.saturating_mul(2);
            continue;
        }
        if rc != 0 || res.is_null() {
            return None;
        }
        let pwd = unsafe { pwd.assume_init() };
        if pwd.pw_dir.is_null() {
            return None;
        }
        let bytes = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_bytes();
        if bytes.is_empty() {
            return None;
        }
        return Some(PathBuf::from(OsStr::from_bytes(bytes)));
    }
    None
}

pub fn resolve_backmux_bin() -> String {
    crate::executable::resolve_installed_self_exe()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "backmux".to_string())
}

pub fn resolve_local_backmux_bin(explicit: Option<&Path>) -> String {
    if let Some(p) = explicit.filter(|p| p.is_absolute() && p.exists()) {
        return p.display().to_string();
    }
    resolve_backmux_bin()
}

#[cfg(feature = "http")]
pub fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    let dt = time::OffsetDateTime::parse(
        s.trim(),
        &time::format_description::well_known::Rfc3339,
    )
    .ok()?;
    let ms = dt.unix_timestamp_nanos() / 1_000_000;
    u64::try_from(ms).ok()
}

#[cfg(not(feature = "http"))]
pub fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    // Compact zero-dep RFC 3339 parser (YYYY-MM-DD[T ]HH:MM:SS[.fff...](Z|±HH:MM)).
    let b = s.trim().as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let num = |a: usize, z: usize| std::str::from_utf8(&b[a..z]).ok()?.parse::<i64>().ok();
    let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
    let (hh, mm, ss) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let mut i = 19;
    let mut frac_ms: i64 = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let mut scale = 100i64;
        while i < b.len() && b[i].is_ascii_digit() {
            if scale > 0 {
                frac_ms += (b[i] - b'0') as i64 * scale;
                scale /= 10;
            }
            i += 1;
        }
    }
    let off_s: i64 = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if i + 6 == b.len() && b[i + 3] == b':' => {
            let secs = num(i + 1, i + 3)? * 3600 + num(i + 4, i + 6)? * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    let y0 = if m <= 2 { y - 1 } else { y };
    let era = y0.div_euclid(400);
    let yoe = y0 - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let total_s = days * 86_400 + hh * 3_600 + mm * 60 + ss - off_s;
    u64::try_from(total_s.checked_mul(1000)?.checked_add(frac_ms)?).ok()
}

pub fn generate_msg_id(used: &[&str]) -> String {
    for _ in 0..64 {
        let id = format!("{:06x}", rand::random::<u32>() & 0x00ff_ffff);
        if !used.contains(&id.as_str()) {
            return id;
        }
    }
    format!("{:06x}", rand::random::<u32>() & 0x00ff_ffff)
}

pub fn validate_broker_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.len() > 80
        || id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.contains('\0')
    {
        return Err(format!("invalid process id: '{id}'"));
    }
    Ok(())
}

pub fn is_valid_msg_id(id: &str) -> bool {
    id.len() == 6 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn msgs_history_path(store_dir: &Path, id: &str) -> Result<PathBuf, String> {
    validate_broker_id(id)?;
    let dir = if store_dir.join("logs").is_dir() {
        store_dir.join("logs")
    } else if store_dir.join("runs").is_dir() {
        store_dir.join("runs")
    } else {
        store_dir.to_path_buf()
    };
    Ok(dir.join(format!("{id}.msgs")))
}

fn with_parent_dir_io<T, F>(path: &Path, op: F) -> io::Result<T>
where
    F: FnOnce(&Path) -> io::Result<T>,
{
    if path.as_os_str().len() < DIRECT_SUN_PATH_MAX {
        return op(path);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no parent"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no filename"))?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        let dir = fs::File::open(parent)?;
        let proc_path = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(file_name);
        op(&proc_path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let _guard = BIND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let cwd_file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(".")
            .ok();
        let prev_path = if cwd_file.is_none() {
            Some(std::env::current_dir()?)
        } else {
            None
        };
        std::env::set_current_dir(parent)?;
        let res = op(Path::new(file_name));
        let restore = if let Some(f) = cwd_file {
            if unsafe { libc::fchdir(f.as_raw_fd()) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        } else if let Some(prev) = prev_path {
            std::env::set_current_dir(&prev)
        } else {
            Ok(())
        };
        restore?;
        res
    }
}

pub fn connect_unix_socket_io(path: &Path) -> io::Result<UnixStream> {
    with_parent_dir_io(path, |p| UnixStream::connect(p))
}

/// Bind a `0600` `UnixListener` in an existing parent directory, handling paths
/// longer than `sockaddr_un.sun_path` (`104` bytes on macOS, `108` on Linux).
/// Only removes an existing stale socket entry—never a regular file.
pub fn bind_unix_listener_io(path: &Path) -> io::Result<UnixListener> {
    use std::os::unix::fs::FileTypeExt;
    with_parent_dir_io(path, |p| {
        if p.symlink_metadata().is_ok_and(|m| m.file_type().is_socket()) {
            let _ = fs::remove_file(p);
        }
        let old_mask = unsafe { libc::umask(0o077) };
        let res = UnixListener::bind(p);
        unsafe {
            libc::umask(old_mask);
        }
        if res.is_ok() {
            let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o600));
        }
        res
    })
}

pub fn bind_service_socket(path: &Path) -> Result<UnixListener, String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create socket dir {}: {e}", parent.display()))?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    bind_unix_listener_io(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn remote_stream(host: &str, argv: &[String]) -> Result<Command, String> {
    if host.is_empty() || host.starts_with('-') || host.chars().any(char::is_control) {
        return Err("Invalid remote machine.".into());
    }
    let id = format!("{:032x}", rand::random::<u128>());
    let mut cmd = Command::new(resolve_backmux_bin());
    cmd.args(["remote", "relay", "--stream", &id, host, "--"])
        .args(argv);
    Ok(cmd)
}

pub fn build_ssh_command(
    host: &str,
    remote_argv: &[String],
    cwd: Option<&str>,
) -> Result<Command, String> {
    if host.is_empty() || host.starts_with('-') || host.chars().any(char::is_control) {
        return Err("Invalid remote host.".into());
    }
    let mut script = String::from(
        "PATH=\"$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH\"; export PATH; ",
    );
    if let Some(dir) = cwd.filter(|s| !s.is_empty()) {
        let escaped = dir.replace('\'', "'\\''");
        script.push_str(&format!("cd '{escaped}' && "));
    }
    let quoted: Vec<String> = remote_argv
        .iter()
        .map(|a| format!("'{}'", a.replace('\'', "'\\''")))
        .collect();
    script.push_str("exec ");
    script.push_str(&quoted.join(" "));
    let mut cmd = Command::new("ssh");
    cmd.args(["-T", "--", host, &script]);
    Ok(cmd)
}

/// Validates an `https://` URL and returns its host.
pub fn parse_https_host(url: &str) -> Result<String, String> {
    if url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err("URL contains whitespace or control characters".into());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("URL must use https:// (got '{url}')"))?;
    let authority = rest
        .split(['#', '?', '/'])
        .next()
        .unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("URL has empty host or disallowed userinfo".into());
    }
    Ok(authority.to_string())
}
