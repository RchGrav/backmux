//! URL validation, environment policy, and cancellable HTTPS downloads for
//! the ACP agent registry and archive installer.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind, Read};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::acp::probe::CancelPipe;

/// Refuses registry environment variables that alter loading, shells, proxies,
/// package managers, or TLS trust (case-insensitive).
pub fn is_forbidden_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "PATH"
            | "NODE_OPTIONS"
            | "NODE_PATH"
            | "PYTHONPATH"
            | "PYTHONHOME"
            | "PYTHONSTARTUP"
            | "PERL5OPT"
            | "RUBYOPT"
            | "BASH_ENV"
            | "ENV"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
            | "NODE_EXTRA_CA_CERTS"
            | "REQUESTS_CA_BUNDLE"
            | "CURL_CA_BUNDLE"
            | "GIT_SSH_COMMAND"
    ) || upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.starts_with("NPM_CONFIG_")
        || upper.starts_with("UV_")
        || upper.starts_with("PIP_")
        || upper.starts_with("YARN_")
        || upper.starts_with("BUN_")
        || upper.ends_with("_PROXY")
}

/// Validates all environment entries from a registry distribution.
pub fn validate_registry_env(env: &BTreeMap<String, String>) -> Result<(), String> {
    for (k, v) in env {
        let mut bytes = k.bytes();
        let valid_name = bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid_name {
            return Err(format!("invalid environment variable name in registry: '{k}'"));
        }
        if is_forbidden_env_key(k) {
            return Err(format!("refused dangerous environment variable '{k}' from registry"));
        }
        if v.bytes().any(|b| matches!(b, b'\0' | b'\n' | b'\r')) {
            return Err(format!("invalid value for environment variable '{k}' in registry"));
        }
    }
    Ok(())
}

/// Parses an `https://` URL and returns its validated host (or `[ipv6]`).
/// Strips `#fragment` and `?query` before authority parsing and rejects any
/// `@` userinfo, control characters, or malformed host/port.
pub fn parse_https_host(url: &str) -> Result<String, String> {
    if url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err("archive URL contains whitespace or control characters".to_string());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("archive URL must use https:// (got '{url}')"))?;
    let before_frag = rest.split('#').next().unwrap_or(rest);
    let before_query = before_frag.split('?').next().unwrap_or(before_frag);
    let authority = before_query.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("archive URL has an empty host".to_string());
    }
    if authority.contains('@') {
        return Err("archive URL must not contain userinfo ('@')".to_string());
    }
    if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| "archive URL has an unclosed IPv6 host".to_string())?;
        let ipv6 = &authority[1..end];
        if ipv6.is_empty()
            || !ipv6
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return Err("archive URL has an invalid IPv6 host".to_string());
        }
        let after = &authority[end + 1..];
        if !after.is_empty() {
            let port = after
                .strip_prefix(':')
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| "archive URL has an invalid port".to_string())?;
            let _ = port.parse::<u16>().map_err(|_| "archive URL port out of range")?;
        }
        return Ok(authority[..=end].to_string());
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err(format!("archive URL has an invalid host '{host}'"));
    }
    if let Some(p) = port {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err() {
            return Err(format!("archive URL has an invalid port '{p}'"));
        }
    }
    Ok(host.to_string())
}

/// Validates an archive URL and returns the display host. Local `file://` or
/// absolute paths are allowed ONLY when `allow_local` is true (i.e. registry
/// was loaded from `BACKMUX_ACP_REGISTRY_FILE`).
pub fn validate_archive_url(url: &str, allow_local: bool) -> Result<String, String> {
    if allow_local && (url.starts_with("file://") || url.starts_with('/')) {
        if url.bytes().any(|b| b.is_ascii_control()) {
            return Err("local archive path contains control characters".to_string());
        }
        return Ok("local file".to_string());
    }
    parse_https_host(url)
}

struct FdGuard(libc::c_int);

impl Drop for FdGuard {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn open_exit_watch(pid: u32) -> FdGuard {
    let fd = unsafe {
        libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0 as libc::c_uint)
    } as libc::c_int;
    FdGuard(fd)
}

#[cfg(target_os = "macos")]
fn open_exit_watch(pid: u32, cancel_fd: libc::c_int) -> FdGuard {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return FdGuard(-1);
    }
    let proc_ev = libc::kevent {
        ident: pid as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    let mut reg_ok = unsafe { libc::kevent(kq, &proc_ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) } == 0;
    if !reg_ok && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
        reg_ok = true;
    }
    if reg_ok && cancel_fd >= 0 {
        let cancel_ev = libc::kevent {
            ident: cancel_fd as usize,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        if unsafe { libc::kevent(kq, &cancel_ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) } != 0 {
            reg_ok = false;
        }
    }
    if !reg_ok {
        unsafe {
            libc::close(kq);
        }
        return FdGuard(-1);
    }
    FdGuard(kq)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn wait_event_fallback(now: Instant, deadline: Instant) {
    // Fallback only when OS lacks pidfd_open / EVFILT_PROC support.
    thread::sleep(deadline.saturating_duration_since(now).min(Duration::from_millis(20)));
}

fn wait_step(watch: &mut FdGuard, cancel_fd: libc::c_int, now: Instant, deadline: Instant) {
    #[cfg(target_os = "linux")]
    {
        if watch.0 >= 0 && cancel_fd >= 0 {
            let mut pfds = [
                libc::pollfd { fd: watch.0, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: cancel_fd, events: libc::POLLIN, revents: 0 },
            ];
            let ms = deadline
                .saturating_duration_since(now)
                .as_millis()
                .clamp(1, i32::MAX as u128) as libc::c_int;
            let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, ms) };
            if rc >= 0 || io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                return;
            }
            *watch = FdGuard(-1);
        }
        // Fallback only when pidfd_open failed or EMFILE left cancel_fd unarmed.
        thread::sleep(deadline.saturating_duration_since(now).min(Duration::from_millis(20)));
    }
    #[cfg(target_os = "macos")]
    {
        if watch.0 >= 0 && cancel_fd >= 0 {
            let rem = deadline.saturating_duration_since(now);
            let ts = libc::timespec {
                tv_sec: rem.as_secs() as libc::time_t,
                tv_nsec: rem.subsec_nanos() as libc::c_long,
            };
            let mut out = unsafe { std::mem::zeroed::<libc::kevent>() };
            let rc = unsafe { libc::kevent(watch.0, std::ptr::null(), 0, &mut out, 1, &ts) };
            if rc >= 0 || io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                return;
            }
            *watch = FdGuard(-1);
        }
        // Fallback only when kqueue failed or EMFILE left cancel_fd unarmed.
        thread::sleep(deadline.saturating_duration_since(now).min(Duration::from_millis(20)));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (watch, cancel_fd);
        wait_event_fallback(now, deadline);
    }
}

/// Waits for `child` using kernel exit + `CancelPipe` events, killing and
/// reaping the child immediately on cancellation or timeout.
pub fn wait_child_cancellable(
    mut child: Child,
    cancel: &CancelPipe,
    deadline: Instant,
    label: &str,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    let stdout_handle = child.stdout.take().map(|mut r| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut r| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            buf
        })
    });
    #[cfg(target_os = "linux")]
    let mut watch = open_exit_watch(child.id());
    #[cfg(target_os = "macos")]
    let mut watch = open_exit_watch(child.id(), cancel.read_fd());
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let mut watch = FdGuard(-1);

    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} cancelled"));
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{label} timed out"));
                }
                wait_step(&mut watch, cancel.read_fd(), now, deadline);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} failed: {e}"));
            }
        }
    };
    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status, stdout, stderr))
}

/// Fetches text from `url` using `curl`, falling back to `wget` ONLY when
/// `curl` is not installed (`ErrorKind::NotFound`).
pub fn fetch_url_text(url: &str, cancel: &CancelPipe) -> Result<(String, bool), String> {
    if let Some(local) = url.strip_prefix("file://") {
        let text = fs::read_to_string(local).map_err(|e| format!("cannot read {local}: {e}"))?;
        return Ok((text, false));
    }
    let is_https = url.starts_with("https://");
    if is_https {
        parse_https_host(url)?;
    }
    let deadline = Instant::now() + Duration::from_secs(15);

    let mut curl = Command::new("curl");
    if is_https {
        curl.args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"]);
    }
    curl.args(["--max-time", "10", "-fsSL", "--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match curl.spawn() {
        Ok(child) => {
            let (status, stdout, stderr) =
                wait_child_cancellable(child, cancel, deadline, "registry fetch")?;
            if !status.success() {
                let detail = String::from_utf8_lossy(&stderr).trim().to_string();
                return Err(if detail.is_empty() {
                    format!("curl registry fetch exited with {status}")
                } else {
                    detail
                });
            }
            let text = String::from_utf8(stdout)
                .map_err(|e| format!("registry response is not UTF-8: {e}"))?;
            return Ok((text, is_https));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot run curl: {e}")),
    }

    let mut wget = Command::new("wget");
    if is_https {
        wget.args(["--https-only", "--secure-protocol=TLSv1_2"]);
    }
    wget.args(["--timeout=10", "-qO-", "--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = wget
        .spawn()
        .map_err(|e| format!("curl or wget is required to fetch ACP registry: {e}"))?;
    let (status, stdout, _) =
        wait_child_cancellable(child, cancel, deadline, "registry fetch")?;
    if !status.success() {
        return Err(format!("ACP registry fetch exited with {status}"));
    }
    let text =
        String::from_utf8(stdout).map_err(|e| format!("registry response is not UTF-8: {e}"))?;
    Ok((text, is_https))
}

#[cfg(test)]
mod tests {
    use super::wait_child_cancellable;
    use crate::acp::probe::CancelPipe;
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn wait_child_cancellable_captures_fast_exit() {
        let cancel = CancelPipe::new().unwrap();
        let child = Command::new("/bin/sh")
            .args(["-c", "printf hello; printf err >&2"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let (st, out, err) = wait_child_cancellable(
            child,
            &cancel,
            Instant::now() + Duration::from_secs(5),
            "test",
        )
        .unwrap();
        assert!(st.success());
        assert_eq!(out, b"hello");
        assert_eq!(err, b"err");
    }

    #[test]
    fn wait_child_cancellable_wakes_promptly_on_cancel() {
        let cancel = CancelPipe::new().unwrap();
        let bg = Arc::clone(&cancel);
        let child = Command::new("/bin/sleep")
            .arg("10")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stopper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            bg.cancel();
        });
        let start = Instant::now();
        let err = wait_child_cancellable(
            child,
            &cancel,
            Instant::now() + Duration::from_secs(5),
            "test",
        )
        .unwrap_err();
        stopper.join().unwrap();
        assert_eq!(err, "test cancelled");
        assert!(
            start.elapsed() < Duration::from_millis(200),
            "cancel wakeup took {:?}",
            start.elapsed()
        );
    }
}
