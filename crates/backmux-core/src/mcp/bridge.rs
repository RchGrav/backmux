//! Host-side MCP Unix socket bridge for sandboxed ACP broker agents.
//!
//! Sandboxed agents have the host store, vault, and config directories hidden.
//! The broker listens on a private `0600` Unix socket inside a `0700` directory
//! that is bind-mounted read-only at `/tmp/.backmux-mcp` inside the sandbox.
//! Each accepted connection runs an in-process `McpServer` on the host with
//! the broker's bound `--session <id>` identity and vault masker, while the
//! sandboxed agent invokes `backmux mcp --bridge /tmp/.backmux-mcp/mcp.sock`
//! as a stdio <-> socket byte relay.

use std::fs;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;

use crate::acp::client::AcpError;
use crate::acp::policy::{BrokerPolicy, PermissionDecision, ToolKind};
use crate::acp::sock::{bind_unix_socket, connect_unix_socket};
use crate::mcp::registry::McpError;
use crate::mcp::{McpServer, McpServerConfig};

/// Host-determined sandbox and policy constraints for a bridged MCP caller.
/// Derived strictly from the calling broker's own launch/policy state, never
/// from tool arguments.
#[derive(Debug, Clone, Default)]
pub struct CallerSandboxPolicy {
    pub sandboxed: bool,
    pub launch_policy_name: Option<String>,
    pub live_policy: Option<Arc<Mutex<BrokerPolicy>>>,
    pub cwd: Option<PathBuf>,
    pub delegated_targets: Arc<Mutex<Vec<String>>>,
}

impl CallerSandboxPolicy {
    pub fn record_delegated(&self, name: &str, id: Option<&str>) {
        let mut list = self
            .delegated_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !name.is_empty() && !list.iter().any(|x| x == name) {
            list.push(name.to_string());
        }
        if let Some(id_val) = id {
            if !id_val.is_empty() && !list.iter().any(|x| x == id_val) {
                list.push(id_val.to_string());
            }
        }
    }

    pub fn delegated_snapshot(&self) -> Vec<String> {
        self.delegated_targets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn delegate_denied(&self) -> bool {
        self.live_policy.as_ref().is_some_and(|p| {
            p.lock()
                .unwrap_or_else(|e| e.into_inner())
                .evaluate(ToolKind::Execute)
                == PermissionDecision::Deny
        })
    }

    pub fn delegate_policy_name(&self) -> Option<String> {
        if let Some(p) = &self.live_policy {
            if let BrokerPolicy::Named(spec) = &*p.lock().unwrap_or_else(|e| e.into_inner()) {
                return Some(spec.name.clone());
            }
        }
        self.launch_policy_name.clone()
    }
}

/// Mount point inside the sandbox holding only `mcp.sock`.
pub const SANDBOX_MCP_BRIDGE_DIR: &str = "/tmp/.backmux-mcp";
/// Socket path inside the sandbox passed to `backmux mcp --bridge`.
pub const SANDBOX_MCP_BRIDGE_SOCK: &str = "/tmp/.backmux-mcp/mcp.sock";

static BRIDGE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Live host-side MCP bridge listener; stops and removes its private directory on drop.
pub struct McpBridgeHandle {
    host_dir: PathBuf,
    sock_path: PathBuf,
    #[cfg(unix)]
    stop_w: Option<fs::File>,
    accept_thread: Option<JoinHandle<()>>,
}

impl McpBridgeHandle {
    /// Creates a private `0700` host directory, binds `mcp.sock` (`0600`), and
    /// spawns an event-driven accept loop serving host-side `McpServer` sessions.
    #[cfg(unix)]
    pub fn start(
        broker_id: &str,
        backmux_bin: String,
        registry_path: PathBuf,
        vault_path: Option<PathBuf>,
        caller_sandbox: CallerSandboxPolicy,
    ) -> Result<Self, AcpError> {
        let host_dir = create_private_bridge_dir(broker_id)?;
        let sock_path = host_dir.join("mcp.sock");
        let listener = match bind_unix_socket(&sock_path) {
            Ok(l) => l,
            Err(e) => {
                let _ = fs::remove_dir_all(&host_dir);
                return Err(e);
            }
        };
        if let Err(e) = listener.set_nonblocking(true) {
            let _ = fs::remove_file(&sock_path);
            let _ = fs::remove_dir_all(&host_dir);
            return Err(AcpError::Io(format!("mcp bridge nonblocking: {e}")));
        }
        let (stop_r, stop_w) = match cloexec_pipe() {
            Ok(p) => p,
            Err(e) => {
                let _ = fs::remove_file(&sock_path);
                let _ = fs::remove_dir_all(&host_dir);
                return Err(AcpError::Io(format!("mcp bridge pipe: {e}")));
            }
        };

        let base_cfg = McpServerConfig {
            session_id: broker_id.to_string(),
            registry_path,
            vault_path,
            expose: Vec::new(),
            backmux_bin,
            caller_sandbox,
        };

        let accept_thread = thread::spawn(move || {
            let lfd = listener.as_raw_fd();
            let sfd = stop_r.as_raw_fd();
            let mut pfds = [
                libc::pollfd { fd: lfd, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: sfd, events: libc::POLLIN, revents: 0 },
            ];
            loop {
                pfds[0].revents = 0;
                pfds[1].revents = 0;
                let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
                if rc < 0 {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if (pfds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                    break;
                }
                if (pfds[0].revents & libc::POLLIN) != 0 {
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                let _ = stream.set_nonblocking(false);
                                let cfg = base_cfg.clone();
                                thread::spawn(move || serve_bridge_connection(stream, cfg));
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(_) => return,
                        }
                    }
                }
                if (pfds[0].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                    break;
                }
            }
        });

        Ok(Self {
            host_dir,
            sock_path,
            stop_w: Some(stop_w),
            accept_thread: Some(accept_thread),
        })
    }

    #[cfg(not(unix))]
    pub fn start(
        _broker_id: &str,
        _backmux_bin: String,
        _registry_path: PathBuf,
        _vault_path: Option<PathBuf>,
        _caller_sandbox: CallerSandboxPolicy,
    ) -> Result<Self, AcpError> {
        Err(AcpError::Protocol("MCP bridge requires Unix sockets".into()))
    }

    pub fn host_dir(&self) -> &Path {
        &self.host_dir
    }

    #[cfg(test)]
    pub fn sock_path(&self) -> &Path {
        &self.sock_path
    }
}

impl Drop for McpBridgeHandle {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            if let Some(mut w) = self.stop_w.take() {
                let _ = w.write_all(b"x");
            }
        }
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
        let _ = fs::remove_file(&self.sock_path);
        let _ = fs::remove_dir_all(&self.host_dir);
    }
}

#[cfg(unix)]
fn sweep_stale_bridge_dirs(base: &Path) {
    use std::os::unix::fs::MetadataExt;
    let uid = unsafe { libc::geteuid() };
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for ent in entries.flatten() {
        let name = ent.file_name();
        let Some(s) = name.to_str() else { continue };
        let Some(rest) = s.strip_prefix("bm-mcp-") else { continue };
        let Some((pid_str, _)) = rest.split_once('-') else { continue };
        let Ok(pid) = pid_str.parse::<i32>() else { continue };
        if pid <= 0 {
            continue;
        }
        let dead = unsafe { libc::kill(pid as libc::pid_t, 0) } < 0
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if !dead {
            continue;
        }
        let p = ent.path();
        if let Ok(md) = fs::symlink_metadata(&p) {
            if md.file_type().is_dir() && md.uid() == uid {
                let _ = fs::remove_file(p.join("mcp.sock"));
                let _ = fs::remove_dir(&p);
            }
        }
    }
}

#[cfg(unix)]
fn create_private_bridge_dir(broker_id: &str) -> Result<PathBuf, AcpError> {
    let base = std::env::temp_dir();
    sweep_stale_bridge_dirs(&base);
    let pid = std::process::id();
    let prefix: String = broker_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(12)
        .collect();
    let tag = if prefix.is_empty() { "agent" } else { prefix.as_str() };
    for _ in 0..32 {
        let seq = BRIDGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("bm-mcp-{pid}-{tag}-{seq}"));
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(AcpError::Io(format!("create mcp bridge dir: {e}"))),
        }
    }
    Err(AcpError::Io("failed to allocate unique mcp bridge dir".into()))
}

#[cfg(unix)]
fn cloexec_pipe() -> io::Result<(fs::File, fs::File)> {
    use std::os::unix::io::FromRawFd;
    let mut fds = [-1 as libc::c_int; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    for fd in fds {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
            return Err(err);
        }
    }
    Ok(unsafe { (fs::File::from_raw_fd(fds[0]), fs::File::from_raw_fd(fds[1])) })
}

#[cfg(unix)]
fn serve_bridge_connection(stream: UnixStream, cfg: McpServerConfig) {
    let Ok(writer) = stream.try_clone() else {
        return;
    };
    let Ok(mut server) = McpServer::open(cfg) else {
        return;
    };
    let _ = server.run_streams(BufReader::new(stream), writer);
}

/// Connects to `sock_path` and relays bytes between stdio and the host MCP bridge.
#[cfg(unix)]
pub fn run_mcp_bridge_client(sock_path: &Path) -> Result<(), McpError> {
    let stream = connect_unix_socket(sock_path)
        .map_err(|e| McpError::Io(format!("connect MCP bridge {}: {e}", sock_path.display())))?;
    let stdin = io::stdin();
    let stdout = io::stdout();
    relay_stdio_socket(stdin.lock(), stdout, stream)
}

#[cfg(not(unix))]
pub fn run_mcp_bridge_client(_sock_path: &Path) -> Result<(), McpError> {
    Err(McpError::Io("MCP bridge requires Unix sockets".into()))
}

#[cfg(unix)]
fn relay_stdio_socket<R, W>(mut stdin: R, mut stdout: W, mut sock_w: UnixStream) -> Result<(), McpError>
where
    R: Read,
    W: Write + Send + 'static,
{
    let mut sock_r = sock_w
        .try_clone()
        .map_err(|e| McpError::Io(format!("clone bridge socket: {e}")))?;
    let s2o = thread::spawn(move || -> io::Result<()> {
        let mut buf = [0u8; 8192];
        loop {
            match sock_r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    stdout.write_all(&buf[..n])?;
                    stdout.flush()?;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    });

    let mut buf = [0u8; 8192];
    loop {
        match stdin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if sock_w.write_all(&buf[..n]).is_err() || sock_w.flush().is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let _ = sock_w.shutdown(std::net::Shutdown::Write);
                let _ = s2o.join();
                return Err(McpError::Io(format!("read stdin: {e}")));
            }
        }
    }
    let _ = sock_w.shutdown(std::net::Shutdown::Write);
    match s2o.join() {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Ok(Err(e)) => Err(McpError::Io(format!("bridge output: {e}"))),
        Err(_) => Err(McpError::Io("bridge output thread panicked".into())),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::BufRead;

    #[test]
    fn host_bridge_serves_initialize_and_catalog_over_unix_socket() {
        let dir = std::env::temp_dir().join(format!("bm-mcp-bridge-t-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let reg = dir.join("mcp.json");
        let handle = McpBridgeHandle::start(
            "sess42",
            "backmux".into(),
            reg,
            None,
            CallerSandboxPolicy::default(),
        )
        .unwrap();

        let mut sock = connect_unix_socket(handle.sock_path()).unwrap();
        let mut reader = BufReader::new(sock.try_clone().unwrap());
        writeln!(
            sock,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{}}}}"#
        )
        .unwrap();
        writeln!(
            sock,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"backmux_catalog","arguments":{{}}}}}}"#
        )
        .unwrap();
        sock.flush().unwrap();
        let _ = sock.shutdown(std::net::Shutdown::Write);

        let mut l1 = String::new();
        let mut l2 = String::new();
        assert!(reader.read_line(&mut l1).unwrap() > 0);
        assert!(reader.read_line(&mut l2).unwrap() > 0);
        assert!(l1.contains("protocolVersion"), "{l1}");
        assert!(l2.contains("Session ID: sess42"), "{l2}");

        let host_dir = handle.host_dir().to_path_buf();
        drop(handle);
        assert!(!host_dir.exists(), "bridge dir should be removed on drop");
        let _ = fs::remove_dir_all(&dir);
    }
}
