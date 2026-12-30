//! Cross-OS browser launch helper for `backmux web --open`.
//!
//! Mints a single-use, short-lived exchange code placed in the URL fragment
//! (`/#login=<code>`), never logged or printed. On WSL2 it probes healthy
//! `/run/WSL/*_interop` sockets so stale inherited `WSL_INTEROP` env vars do
//! not silently hang browser launch.
use super::auth::{AuthStore, Role};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

pub(super) fn launch_browser_with_code(
    auth: &Arc<AuthStore>,
    scheme: &str,
    bound: SocketAddr,
    domain: Option<&str>,
) {
    let code = auth.create_exchange_code(Role::Operator);
    let host = if let Some(d) = domain {
        d.to_string()
    } else if bound.ip().is_unspecified() {
        if bound.is_ipv6() {
            "[::1]".into()
        } else {
            "127.0.0.1".into()
        }
    } else if bound.is_ipv6() {
        format!("[{}]", bound.ip())
    } else {
        bound.ip().to_string()
    };
    let port_part =
        if (scheme == "https" && bound.port() == 443) || (scheme == "http" && bound.port() == 80) {
            String::new()
        } else {
            format!(":{}", bound.port())
        };
    // Never log the fragment or code; it is redeemed once for an HttpOnly cookie.
    let url = format!("{scheme}://{host}{port_part}/#login={code}");
    std::thread::spawn(move || {
        if let Err(err) = open_browser_url(&url) {
            eprintln!("backmux web: could not open browser automatically: {err}");
        }
    });
}

pub(crate) fn open_browser_url(url: &str) -> Result<(), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err("unsupported URL scheme".into());
    }
    if url
        .chars()
        .any(|c| c <= ' ' || matches!(c, '"' | '\'' | '<' | '>' | '`' | '$'))
    {
        return Err("URL contains rejected characters".into());
    }
    if is_wsl() {
        return open_wsl_url(url);
    }
    #[cfg(target_os = "macos")]
    let (bin, args): (&str, &[&str]) = ("/usr/bin/open", &[url]);
    #[cfg(not(target_os = "macos"))]
    let (bin, args): (&str, &[&str]) = ("xdg-open", &[url]);
    Command::new(bin)
        .env_remove("BROWSER")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("{bin}: {e}"))
        .and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err(format!("{bin} exited with {status}"))
            }
        })
}

pub(super) fn interop_sockets() -> Vec<PathBuf> {
    let mut sockets: Vec<PathBuf> = Vec::new();
    if let Some(cur) = std::env::var_os("WSL_INTEROP").map(PathBuf::from) {
        sockets.push(cur);
    }
    if let Ok(entries) = std::fs::read_dir("/run/WSL") {
        let mut found: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let name = p.file_name()?.to_str()?;
                if !name.ends_with("_interop") || name == "1_interop" {
                    return None;
                }
                let mtime = e.metadata().ok()?.modified().ok()?;
                Some((mtime, p))
            })
            .collect();
        found.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (_, p) in found {
            if !sockets.contains(&p) {
                sockets.push(p);
            }
        }
    }
    sockets
}

fn open_wsl_url(url: &str) -> Result<(), String> {
    let sockets = interop_sockets();
    let ps = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";
    for sock in sockets {
        let mut child = match Command::new(ps)
            .env("WSL_INTEROP", &sock)
            .args(["-NoProfile", "-Command", &format!("Start-Process '{url}'")])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => continue,
        };
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
    }
    Err("no working WSL interop socket found".into())
}

fn is_wsl() -> bool {
    let has_interop = std::env::var_os("WSL_INTEROP").is_some()
        || std::path::Path::new("/proc/sys/fs/binfmt_misc/WSLInterop").exists()
        || std::path::Path::new("/proc/sys/fs/binfmt_misc/WSLInterop-late").exists();
    if !has_interop {
        return false;
    }
    let text = std::fs::read_to_string("/proc/version")
        .or_else(|_| std::fs::read_to_string("/proc/sys/kernel/osrelease"))
        .unwrap_or_default();
    text.contains("microsoft") || text.contains("Microsoft") || text.contains("WSL")
}
