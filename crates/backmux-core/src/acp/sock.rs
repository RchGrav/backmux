//! Local Unix-domain socket helpers for the ACP broker.
//!
//! Keeps socket bind and connect under the OS `sun_path` limit (104 bytes on
//! macOS, 108 bytes on Linux) using `/proc/self/fd/<dirfd>/<name>` on Linux and
//! a mutex-guarded relative `chdir` on other Unix targets. Enforces liveness
//! checks before unlinking stale sockets and binds under `umask(0077)` so there
//! is no world/group-accessible permission window.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::thread;

use crate::acp::client::AcpError;

/// Conservative threshold below macOS's 104-byte and Linux's 108-byte `sun_path`
/// limit; paths at or above this length bind/connect via a short directory-fd or
/// relative filename path.
const DIRECT_SUN_PATH_MAX: usize = 96;

/// Serializes process-wide `umask` (and on non-Linux, `chdir`) during bind.
static BIND_LOCK: Mutex<()> = Mutex::new(());

/// Validates that a broker ID is safe to embed in `<id>.acp.sock` and `<id>.acp`.
pub fn validate_broker_id(id: &str) -> Result<(), AcpError> {
    if id.is_empty()
        || id.len() > 80
        || id == "."
        || id == ".."
        || id.contains('/')
        || id.contains('\\')
        || id.contains('\0')
    {
        return Err(AcpError::Protocol(format!("invalid ACP broker id: '{id}'")));
    }
    Ok(())
}

/// Returns `<store_dir>/console/<id>.acp.sock`.
pub fn broker_socket_path(store_dir: &Path, id: &str) -> Result<PathBuf, AcpError> {
    validate_broker_id(id)?;
    Ok(store_dir.join("console").join(format!("{id}.acp.sock")))
}

/// Returns `<store_dir>/logs/<id>.acp`.
pub fn broker_event_log_path(store_dir: &Path, id: &str) -> Result<PathBuf, AcpError> {
    validate_broker_id(id)?;
    Ok(store_dir.join("logs").join(format!("{id}.acp")))
}

fn with_parent_dir<T, F>(path: &Path, op: F) -> Result<T, AcpError>
where
    F: FnOnce(&Path) -> io::Result<T>,
{
    if path.as_os_str().len() < DIRECT_SUN_PATH_MAX {
        return op(path).map_err(|e| AcpError::Io(format!("{}: {e}", path.display())));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| AcpError::Io(format!("socket path has no parent: {}", path.display())))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| AcpError::Io(format!("socket path has no filename: {}", path.display())))?;

    #[cfg(target_os = "linux")]
    {
        use std::os::unix::io::AsRawFd;
        let dir = fs::File::open(parent).map_err(|e| {
            AcpError::Io(format!("failed to open socket dir {}: {e}", parent.display()))
        })?;
        let proc_path = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(file_name);
        op(&proc_path).map_err(|e| AcpError::Io(format!("{}: {e}", path.display())))
    }

    #[cfg(not(target_os = "linux"))]
    {
        let prev = std::env::current_dir()
            .map_err(|e| AcpError::Io(format!("failed to read current_dir: {e}")))?;
        std::env::set_current_dir(parent).map_err(|e| {
            AcpError::Io(format!("failed to chdir to {}: {e}", parent.display()))
        })?;
        let res = op(Path::new(file_name));
        let restore = std::env::set_current_dir(&prev);
        if let Err(re) = restore {
            return Err(AcpError::Io(format!(
                "failed to restore current_dir {}: {re}",
                prev.display()
            )));
        }
        res.map_err(|e| AcpError::Io(format!("{}: {e}", path.display())))
    }
}

/// Binds a Unix-domain stream listener at `path` with owner-only `0600` mode.
/// Refuses to start if an existing broker is already listening on `path`.
pub fn bind_unix_socket(path: &Path) -> Result<UnixListener, AcpError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| {
                AcpError::Io(format!(
                    "failed to create socket directory {}: {e}",
                    parent.display()
                ))
            })?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }

    let _guard = BIND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if path.exists() {
        if connect_unix_socket_unlocked(path).is_ok() {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".acp.sock"))
                .unwrap_or("unknown");
            return Err(AcpError::Io(format!("broker {name} is already running")));
        }
        let _ = fs::remove_file(path);
    }

    let old_umask = unsafe { libc::umask(0o077) };
    let bind_res = with_parent_dir(path, |p| UnixListener::bind(p));
    unsafe {
        libc::umask(old_umask);
    }
    let listener = bind_res?;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| {
        let _ = fs::remove_file(path);
        AcpError::Io(format!(
            "failed to set mode 0600 on socket {}: {e}",
            path.display()
        ))
    })?;
    Ok(listener)
}

fn connect_unix_socket_unlocked(path: &Path) -> Result<UnixStream, AcpError> {
    with_parent_dir(path, |p| UnixStream::connect(p))
}

/// Connects to an existing Unix-domain stream socket at `path`.
pub fn connect_unix_socket(path: &Path) -> Result<UnixStream, AcpError> {
    #[cfg(not(target_os = "linux"))]
    let _guard = BIND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    connect_unix_socket_unlocked(path)
}

/// Proxies stdin/stdout bidirectionally to a broker Unix-domain socket.
pub fn run_stdio_to_socket(path: &Path) -> Result<(), AcpError> {
    let sock_read = connect_unix_socket(path)?;
    let mut sock_write = sock_read
        .try_clone()
        .map_err(|e| AcpError::Io(format!("failed to clone broker socket: {e}")))?;
    let sock_shutdown = sock_read
        .try_clone()
        .map_err(|e| AcpError::Io(format!("failed to clone broker socket: {e}")))?;

    let s2o = thread::spawn(move || -> Result<(), AcpError> {
        let mut reader = sock_read;
        let mut out = io::stdout();
        let mut buf = [0u8; 8192];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| AcpError::Io(format!("broker socket read error: {e}")))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])
                .and_then(|_| out.flush())
                .map_err(|e| AcpError::Io(format!("stdout write error: {e}")))?;
        }
        Ok(())
    });

    let i2s = thread::spawn(move || -> Result<(), AcpError> {
        let mut stdin = io::stdin();
        let mut buf = [0u8; 8192];
        loop {
            let n = stdin
                .read(&mut buf)
                .map_err(|e| AcpError::Io(format!("stdin read error: {e}")))?;
            if n == 0 {
                break;
            }
            sock_write
                .write_all(&buf[..n])
                .and_then(|_| sock_write.flush())
                .map_err(|e| AcpError::Io(format!("broker socket write error: {e}")))?;
        }
        let _ = sock_write.shutdown(std::net::Shutdown::Write);
        Ok(())
    });

    let r_out = s2o
        .join()
        .map_err(|_| AcpError::Protocol("socket-to-stdout thread panicked".to_string()))?;
    let _ = sock_shutdown.shutdown(std::net::Shutdown::Both);
    if i2s.is_finished() {
        let _ = i2s.join();
    }
    r_out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;
    use rand::RngCore;

    #[test]
    fn binds_and_connects_over_108_byte_path_and_rejects_live_socket() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let root = std::env::temp_dir().join(format!(
            "bm-longsock-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        let deep = root
            .join("a_very_long_directory_segment_for_sun_path_testing")
            .join("another_very_long_directory_segment_for_sun_path_testing")
            .join("console");
        let sock_path = deep.join("session123.acp.sock");
        assert!(sock_path.as_os_str().len() > 110);

        let listener = bind_unix_socket(&sock_path).unwrap();
        let mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // Second bind against a live listener must refuse to start.
        let dup_err = bind_unix_socket(&sock_path).unwrap_err();
        assert!(dup_err.to_string().contains("already running"), "{dup_err}");
        // Drain the liveness-probe connection from the listen backlog.
        let _ = listener.accept().unwrap();

        let sp = sock_path.clone();
        let client_t = thread::spawn(move || {
            let mut s = connect_unix_socket(&sp).unwrap();
            s.write_all(b"ping").unwrap();
        });
        let (mut server_s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4];
        server_s.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"ping");
        client_t.join().unwrap();

        let _ = fs::remove_dir_all(&root);
    }
}
