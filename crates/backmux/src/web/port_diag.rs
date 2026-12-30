//! Actionable same-UID port conflict diagnostics for `backmux web` / peer listeners (#131).
//!
//! When `TcpListener::bind` fails with `EADDRINUSE`, inspects same-UID listening
//! TCP sockets (`lsof -b` on macOS with a 2s bounded timeout inside `spawn_blocking`,
//! `/proc/net/tcp*` + `/proc/<pid>/fd` on Linux) and reports exact owning `PID`,
//! executable `comm`, bound `addr:port`, and concrete recovery commands.
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;

const LSOF_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortOwner {
    pub pid: u32,
    pub comm: String,
    pub addr: String,
}

/// Suggest a valid non-privileged alternative port distinct from `port` (safely wrapping `65535`).
pub fn suggest_alt_port(port: u16) -> u16 {
    if port == u16::MAX {
        1024
    } else {
        port.saturating_add(1).max(1024)
    }
}

/// Bind `addr` or return an actionable diagnostic naming any same-UID process holding the port.
pub(super) async fn bind_listener_with_diag(
    label: &str,
    addr: SocketAddr,
) -> Result<TcpListener, String> {
    match TcpListener::bind(addr).await {
        Ok(listener) => Ok(listener),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            let port = addr.port();
            let owners = tokio::time::timeout(
                LSOF_TIMEOUT,
                tokio::task::spawn_blocking(move || find_same_uid_port_owners(port)),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
            Err(format_addr_in_use_with_owners(label, addr, &err, &owners))
        }
        Err(err) => Err(format!("Failed to bind {label} {addr}: {err}")),
    }
}

/// Format an actionable `EADDRINUSE` diagnostic including same-UID socket owner lookup.
pub fn format_addr_in_use(label: &str, addr: SocketAddr, err: &std::io::Error) -> String {
    let owners = find_same_uid_port_owners(addr.port());
    format_addr_in_use_with_owners(label, addr, err, &owners)
}

fn format_addr_in_use_with_owners(
    label: &str,
    addr: SocketAddr,
    err: &std::io::Error,
    owners: &[PortOwner],
) -> String {
    if label == "HTTP-01 listener" {
        return format!("HTTP-01 listener {addr} is already in use. Map public TCP 80 to a free --http-addr such as {}:8080.", addr.ip());
    }
    let alt_port = suggest_alt_port(addr.port());
    if let Some(owner) = owners.first() {
        format!(
            "Failed to bind {label} {addr}: {err}. Port {} is already held by same-UID process '{}' (PID {}, {}). Recovery: stop it (`kill {}`), bind another port (`backmux web --https-addr {}:{}`), or use SSH-cord peer mode (`backmux peer join --ssh ...`).",
            addr.port(),
            owner.comm,
            owner.pid,
            owner.addr,
            owner.pid,
            addr.ip(),
            alt_port,
        )
    } else {
        format!(
            "Failed to bind {label} {addr}: {err}. Port {} is in use by another process (possibly another UID). Recovery: inspect listeners (`backmux ports` or `lsof -iTCP:{} -sTCP:LISTEN`), bind another port (`backmux web --https-addr {}:{}`), or use SSH-cord peer mode.",
            addr.port(),
            addr.port(),
            addr.ip(),
            alt_port,
        )
    }
}

/// Read all stdout from a spawned child with a strict OS `poll(2)` deadline (zero busy-wait),
/// killing and reaping the child if it exceeds `timeout`.
#[cfg(target_os = "macos")]
fn read_child_stdout_bounded(
    mut child: std::process::Child,
    timeout: Duration,
) -> Option<Vec<u8>> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::time::Instant;

    let mut stdout = child.stdout.take()?;
    let fd = stdout.as_raw_fd();
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let ms = remaining.as_millis().min(i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, ms.max(1)) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        if rc == 0 {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                out.extend_from_slice(&buf[..n]);
                if out.len() > 256 * 1024 {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let _ = child.wait();
    Some(out)
}

/// Find same-UID processes currently listening on TCP `port` on macOS (invoked only on `EADDRINUSE`).
/// Uses `-b` to avoid blocking on dead kernel/FUSE/NFS mounts and enforces a 2s bounded timeout.
#[cfg(target_os = "macos")]
pub fn find_same_uid_port_owners(port: u16) -> Vec<PortOwner> {
    use std::process::{Command, Stdio};
    let uid = unsafe { libc::geteuid() };
    let mut owners = Vec::new();
    let Ok(child) = Command::new("/usr/sbin/lsof")
        .args([
            "-b",
            "-nP",
            &format!("-iTCP:{port}"),
            "-sTCP:LISTEN",
            "-Fpcnu",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return owners;
    };
    let Some(bytes) = read_child_stdout_bounded(child, LSOF_TIMEOUT) else {
        return owners;
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut cur_pid: Option<u32> = None;
    let mut cur_comm = String::new();
    let mut cur_uid: Option<u32> = None;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            cur_pid = rest.parse::<u32>().ok();
            cur_comm.clear();
            cur_uid = None;
        } else if let Some(rest) = line.strip_prefix('c') {
            cur_comm = rest.to_string();
        } else if let Some(rest) = line.strip_prefix('u') {
            cur_uid = rest.parse::<u32>().ok();
        } else if let Some(rest) = line.strip_prefix('n') {
            if let (Some(pid), Some(row_uid)) = (cur_pid, cur_uid) {
                if row_uid == uid && !owners.iter().any(|o: &PortOwner| o.pid == pid) {
                    owners.push(PortOwner {
                        pid,
                        comm: if cur_comm.is_empty() {
                            "unknown".into()
                        } else {
                            cur_comm.clone()
                        },
                        addr: format!("tcp:{rest}"),
                    });
                }
            }
        }
    }
    owners
}

#[cfg(target_os = "linux")]
pub fn find_same_uid_port_owners(port: u16) -> Vec<PortOwner> {
    use std::collections::HashSet;
    let uid = unsafe { libc::geteuid() };
    let port_hex = format!("{port:04X}");
    let mut inodes = HashSet::new();
    for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(raw) = std::fs::read_to_string(table) else {
            continue;
        };
        for line in raw.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 10 {
                continue;
            }
            let local = cols[1];
            let state = cols[3];
            let row_uid = cols[7].parse::<u32>().unwrap_or(u32::MAX);
            if state == "0A" && row_uid == uid {
                if let Some((_, phex)) = local.rsplit_once(':') {
                    if phex.eq_ignore_ascii_case(&port_hex) {
                        inodes.insert(format!("socket:[{}]", cols[9]));
                    }
                }
            }
        }
    }
    let mut owners = Vec::new();
    if inodes.is_empty() {
        return owners;
    }
    let Ok(proc_rd) = std::fs::read_dir("/proc") else {
        return owners;
    };
    for entry in proc_rd.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let fd_dir = entry.path().join("fd");
        let Ok(fds) = std::fs::read_dir(fd_dir) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let target = link.to_string_lossy();
            if inodes.contains(target.as_ref()) {
                let comm = std::fs::read_to_string(entry.path().join("comm"))
                    .unwrap_or_else(|_| "unknown".into())
                    .trim()
                    .to_string();
                owners.push(PortOwner {
                    pid,
                    comm,
                    addr: format!("tcp:*:{port}"),
                });
                break;
            }
        }
    }
    owners
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn find_same_uid_port_owners(_port: u16) -> Vec<PortOwner> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn addr_in_use_reports_owning_same_uid_pid_and_comm() {
        let held = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = held.local_addr().unwrap();
        let err = bind_listener_with_diag("HTTPS listener", addr)
            .await
            .unwrap_err();
        let my_pid = std::process::id().to_string();
        assert!(
            err.contains(&my_pid),
            "expected owning PID {my_pid} in diagnostic, got: {err}"
        );
        assert!(err.contains(&addr.port().to_string()));
        assert!(err.contains("kill "));
    }

    #[test]
    fn alt_port_wraps_safely_from_65535() {
        assert_eq!(suggest_alt_port(8787), 8788);
        assert_eq!(suggest_alt_port(80), 1024);
        assert_eq!(suggest_alt_port(65535), 1024);
        assert_ne!(suggest_alt_port(65535), 65535);
    }
}
