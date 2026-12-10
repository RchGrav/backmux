//! Broker record inspection and early-exit diagnostics for `ui::agent_conn`.

use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
use std::ffi::CString;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

pub(crate) enum BrokerRecState {
    Unknown,
    Exited(String),
    Running(i32),
}

pub(crate) fn read_broker_record_json(sock: &Path) -> Option<(PathBuf, String, serde_json::Value)> {
    let name = sock.file_name()?.to_str()?;
    let id = name.strip_suffix(".acp.sock")?;
    let store = sock.parent()?.parent()?;
    for cand in [
        store.join(format!("{id}.json")),
        store.join("runs").join(format!("{id}.json")),
    ] {
        if let Ok(text) = std::fs::read_to_string(&cand) {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                return Some((store.to_path_buf(), id.to_string(), v));
            }
        }
    }
    None
}

pub(crate) fn describe_early_broker_exit(sock: &Path, wait_status: Option<i32>) -> String {
    let mut reason = if let Some(st) = wait_status {
        if libc::WIFSIGNALED(st) {
            format!(
                "the broker was killed by signal {} while starting",
                libc::WTERMSIG(st)
            )
        } else if libc::WIFEXITED(st) {
            format!(
                "the broker exited with code {} while starting",
                libc::WEXITSTATUS(st)
            )
        } else {
            "the broker exited while starting".to_string()
        }
    } else if let Some((_, _, v)) = read_broker_record_json(sock) {
        if let Some(sig) = v
            .get("exit_signal")
            .or_else(|| v.get("signal"))
            .and_then(|n| n.as_i64())
        {
            format!("the broker was killed by signal {sig} while starting")
        } else if let Some(code) = v.get("exit_code").and_then(|n| n.as_i64()) {
            format!("the broker exited with code {code} while starting")
        } else {
            "the broker exited while starting".to_string()
        }
    } else {
        "the broker exited while starting".to_string()
    };
    if let Some((store, id, _)) = read_broker_record_json(sock) {
        for logp in [
            store.join(format!("{id}.log")),
            store.join("logs").join(format!("{id}.log")),
        ] {
            if let Ok(log) = std::fs::read_to_string(&logp) {
                if let Some(last) = log.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
                    let clean = last
                        .strip_prefix("backmux: error: ")
                        .or_else(|| last.strip_prefix("backmux: "))
                        .unwrap_or(last);
                    reason.push_str(": ");
                    reason.push_str(clean);
                }
                break;
            }
        }
    }
    reason
}

pub(crate) fn read_broker_record_state(sock: &Path) -> BrokerRecState {
    let Some((_, _, v)) = read_broker_record_json(sock) else {
        return BrokerRecState::Unknown;
    };
    if matches!(
        v.get("state").and_then(|s| s.as_str()),
        Some("exited" | "stopped" | "failed")
    ) || matches!(
        v.get("status").and_then(|s| s.as_str()),
        Some("exited" | "stopped" | "failed" | "lost")
    ) {
        return BrokerRecState::Exited(describe_early_broker_exit(sock, None));
    }
    match v.get("pid").and_then(|p| p.as_i64()) {
        Some(pid) if pid > 1 => BrokerRecState::Running(pid as i32),
        _ => BrokerRecState::Unknown,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn wait_for_record_exit_stamp(sock: &Path, max_wait: Duration) {
    let Some((store, _, _)) = read_broker_record_json(sock) else {
        return;
    };
    let has_stamp = || {
        read_broker_record_json(sock).is_some_and(|(_, _, v)| {
            v.get("exit_code").is_some()
                || v.get("exit_signal").is_some()
                || v.get("signal").is_some()
                || matches!(
                    v.get("state").and_then(|s| s.as_str()),
                    Some("exited" | "stopped" | "failed")
                )
        })
    };
    if has_stamp() {
        return;
    }
    let ifd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if ifd < 0 {
        return;
    }
    for dir in [store.clone(), store.join("runs")] {
        if let Ok(cp) = CString::new(dir.as_os_str().as_bytes()) {
            unsafe {
                libc::inotify_add_watch(
                    ifd,
                    cp.as_ptr(),
                    libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_CREATE,
                );
            }
        }
    }
    let deadline = Instant::now() + max_wait;
    while !has_stamp() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let rem = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(200) as libc::c_int;
        let mut pfd = libc::pollfd {
            fd: ifd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, rem.max(1)) };
        if rc <= 0 {
            break;
        }
        let mut drain = [0u8; 512];
        while unsafe { libc::read(ifd, drain.as_mut_ptr().cast(), drain.len()) } > 0 {}
    }
    unsafe {
        libc::close(ifd);
    }
}
