//! Actionable same-UID port conflict diagnostics for `backmux web` / peer listeners (#131).
//!
//! When `TcpListener::bind` fails with `EADDRINUSE`, inspects same-UID listening
//! TCP sockets (`lsof` on macOS, `/proc/net/tcp*` + `/proc/<pid>/fd` on Linux)
//! and reports exact owning `PID`, executable `comm`, bound `addr:port`, and
//! concrete recovery commands.
use std::net::SocketAddr;
use tokio::net::TcpListener;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortOwner {
    pub pid: u32,
    pub comm: String,
    pub addr: String,
}

/// Bind `addr` or return an actionable diagnostic naming any same-UID process holding the port.
pub(super) async fn bind_listener_with_diag(
    label: &str,
    addr: SocketAddr,
) -> Result<TcpListener, String> {
    match TcpListener::bind(addr).await {
        Ok(listener) => Ok(listener),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            Err(format_addr_in_use(label, addr, &err))
        }
        Err(err) => Err(format!("Failed to bind {label} {addr}: {err}")),
    }
}

/// Format an actionable `EADDRINUSE` diagnostic including same-UID socket owner lookup.
pub fn format_addr_in_use(label: &str, addr: SocketAddr, err: &std::io::Error) -> String {
    let owners = find_same_uid_port_owners(addr.port());
    let alt_port = addr.port().saturating_add(1).max(1024);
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

/// Find same-UID processes currently listening on TCP `port` on macOS (invoked only on `EADDRINUSE`).
#[cfg(target_os = "macos")]
pub fn find_same_uid_port_owners(port: u16) -> Vec<PortOwner> {
    use std::process::Command;
    let uid = unsafe { libc::geteuid() };
    let mut owners = Vec::new();
    let out = Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            &format!("-iTCP:{port}"),
            "-sTCP:LISTEN",
            "-Fpcnu",
        ])
        .output();
    let Ok(out) = out else {
        return owners;
    };
    let text = String::from_utf8_lossy(&out.stdout);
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
}
