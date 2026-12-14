//! Local Unix-domain socket helpers for the ACP broker.
//!
//! Keeps socket bind and connect under the OS `sun_path` limit (104 bytes on
//! macOS, 108 bytes on Linux) using `/proc/self/fd/<dirfd>/<name>` on Linux and
//! a mutex-guarded relative `chdir` on other Unix targets. A broker first takes
//! an exclusive `flock` on `<id>.acp.lock` (`lock_broker`); holding it, the
//! broker removes any stale socket file and binds under `umask(0077)`, so there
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
pub(crate) const DIRECT_SUN_PATH_MAX: usize = 96;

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

/// Returns `<store_dir>/logs/<id>.acp`, the base path of the event log;
/// its segments are `<id>.acp.<N>`.
pub fn broker_event_log_path(store_dir: &Path, id: &str) -> Result<PathBuf, AcpError> {
    validate_broker_id(id)?;
    Ok(store_dir.join("logs").join(format!("{id}.acp")))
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
        let prev = std::env::current_dir()?;
        std::env::set_current_dir(parent)?;
        let res = op(Path::new(file_name));
        let restore = std::env::set_current_dir(&prev);
        if let Err(re) = restore {
            return Err(re);
        }
        res
    }
}

fn with_parent_dir<T, F>(path: &Path, op: F) -> Result<T, AcpError>
where
    F: FnOnce(&Path) -> io::Result<T>,
{
    with_parent_dir_io(path, op).map_err(|e| AcpError::Io(format!("{}: {e}", path.display())))
}

fn ensure_parent_dir(path: &Path) -> Result<(), AcpError> {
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
    Ok(())
}

/// How long `lock_broker` retries a held lock before it reports that the
/// broker is already running.
const LOCK_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// An exclusive lock on a broker's `<id>.acp.lock`, held for the broker's
/// lifetime. Dropping it releases the lock.
pub struct BrokerLock {
    _file: fs::File,
}

/// Takes the exclusive lock for the broker whose socket is `sock_path`
/// (`<id>.acp.sock` locks `<id>.acp.lock`). Fails with
/// `AcpError::AlreadyRunning` when another broker holds it.
pub fn lock_broker(sock_path: &Path, id: &str) -> Result<BrokerLock, AcpError> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    let lock_path = sock_path.with_extension("lock");
    ensure_parent_dir(&lock_path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| AcpError::Io(format!("failed to open {}: {e}", lock_path.display())))?;
    // A broker that has just ended, or a child forked by this process that has
    // not yet reached exec, can hold the lock for a moment. No event reports a
    // lock's release, and a blocking flock has no time limit: look every 20 ms.
    let deadline = std::time::Instant::now() + LOCK_WAIT;
    loop {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(BrokerLock { _file: file });
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::WouldBlock {
            return Err(AcpError::Io(format!("failed to lock {}: {err}", lock_path.display())));
        }
        if std::time::Instant::now() >= deadline {
            return Err(AcpError::AlreadyRunning(id.to_string()));
        }
        thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Binds a Unix-domain stream listener at `path` with owner-only `0600` mode.
/// The caller must hold the broker's lock (`lock_broker`): any file already
/// at `path` is then a stale socket, and the new one replaces it.
///
/// The socket is bound and listening under a temporary name, then renamed into
/// place, so a client that sees `path` appear can connect. Why: a client that
/// woke on the name and connected between bind and listen was refused, and on
/// macOS no later event woke it again (it waited out its whole timeout).
pub fn bind_unix_socket(path: &Path) -> Result<UnixListener, AcpError> {
    ensure_parent_dir(path)?;
    let _guard = BIND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.new"));
    let _ = fs::remove_file(&tmp);

    let listener = bind_private(&tmp)?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        AcpError::Io(format!("failed to place socket {}: {e}", path.display()))
    })?;
    Ok(listener)
}

/// Binds in a private service directory. Reject an occupied name even if it
/// belongs to another socket. Callers publish the endpoint after setup.
pub(crate) fn bind_service_socket(path: &Path) -> Result<UnixListener, AcpError> {
    let _guard = BIND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    bind_private(path)
}

fn bind_private(path: &Path) -> Result<UnixListener, AcpError> {
    let old_umask = unsafe { libc::umask(0o077) };
    let bind_res = with_parent_dir(path, |p| UnixListener::bind(p));
    unsafe { libc::umask(old_umask) };
    let listener = bind_res?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| {
        let _ = fs::remove_file(path);
        AcpError::Io(format!("failed to set socket permissions {}: {e}", path.display()))
    })?;
    Ok(listener)
}

/// Connects to an existing Unix-domain stream socket at `path`, preserving the
/// underlying `io::ErrorKind` (such as `NotFound` or `ConnectionRefused`).
pub fn connect_unix_socket_io(path: &Path) -> io::Result<UnixStream> {
    #[cfg(not(target_os = "linux"))]
    let _guard = BIND_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    with_parent_dir_io(path, |p| UnixStream::connect(p))
}

/// Connects to an existing Unix-domain stream socket at `path`.
pub fn connect_unix_socket(path: &Path) -> Result<UnixStream, AcpError> {
    connect_unix_socket_io(path).map_err(|e| AcpError::Io(format!("{}: {e}", path.display())))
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
    fn binds_and_connects_over_108_byte_path_and_locks_one_broker_per_id() {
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

        let lock = lock_broker(&sock_path, "session123").unwrap();
        let listener = bind_unix_socket(&sock_path).unwrap();
        let mode = fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!deep.join(".session123.acp.sock.new").exists(), "the temporary name is left");

        // A second broker on the same id is refused while the lock is held.
        let dup_err = lock_broker(&sock_path, "session123").err().unwrap();
        assert_eq!(dup_err.to_string(), "error: broker session123 is already running");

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

        drop(lock);
        assert!(lock_broker(&sock_path, "session123").is_ok());
        let _ = fs::remove_dir_all(&root);
    }
}
