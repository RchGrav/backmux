//! Safe Unix-domain socket bind and connect helpers for the sandbox proxy.
//!
//! Solves two problems simultaneously:
//! 1. Arbitrary-length store/HOME paths exceeding Linux's 108-byte `sun_path`
//!    limit (using `/proc/self/fd/<dirfd>/<name>` on Linux).
//! 2. Symlink-swap defense when connecting to sockets in the shared bridge dir
//!    (opening with `O_PATH | O_NOFOLLOW`, verifying `S_ISSOCK` and owner UID
//!    via `fstat`, and connecting through `/proc/self/fd/<fd>`).

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "linux"))]
use std::sync::Mutex;

#[cfg(not(target_os = "linux"))]
static CWD_SOCK_LOCK: Mutex<()> = Mutex::new(());

/// Runs `f` with the process working directory temporarily switched to `parent`
/// via `fchdir` so Unix socket bind/connect uses only the short basename and
/// never exceeds macOS's 103-byte `SUN_LEN` limit.
#[cfg(not(target_os = "linux"))]
fn with_parent_cwd<T, F>(parent: &Path, f: F) -> io::Result<T>
where
    F: FnOnce() -> io::Result<T>,
{
    let _guard = CWD_SOCK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let c_dot = CString::new(".").unwrap();
    let c_parent = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in socket dir"))?;
    // SAFETY: valid C strings and standard POSIX open/fchdir/close calls.
    let saved_raw = unsafe {
        libc::open(
            c_dot.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if saved_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let saved_fd = unsafe { OwnedFd::from_raw_fd(saved_raw) };

    let dir_raw = unsafe {
        libc::open(
            c_parent.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if dir_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_raw) };

    if unsafe { libc::fchdir(dir_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let res = f();
    unsafe {
        let _ = libc::fchdir(saved_fd.as_raw_fd());
    }
    res
}

/// Binds a non-blocking `0600` Unix-domain listener at `path`, working around
/// the 108-byte `sun_path` limit via `/proc/self/fd/<dirfd>/<name>` on Linux.
pub fn bind_unix_0600(path: &Path) -> io::Result<UnixListener> {
    let _ = fs::remove_file(path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no parent"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no filename"))?;

    #[cfg(target_os = "linux")]
    let listener = {
        let dir = fs::File::open(parent)?;
        let proc_path = PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(file_name);
        UnixListener::bind(&proc_path)?
    };

    #[cfg(not(target_os = "linux"))]
    let listener = with_parent_cwd(parent, || UnixListener::bind(Path::new(file_name)))?;

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Connects to a Unix-domain socket at `path` without following a final symlink,
/// verifying via `fstat` that the target is a socket owned by the current EUID,
/// and bypassing the 108-byte `sun_path` limit on Linux.
pub fn connect_unix_nofollow(path: &Path) -> io::Result<UnixStream> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no parent"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path has no filename"))?;

    #[cfg(target_os = "linux")]
    {
        let c_parent = CString::new(parent.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in socket dir"))?;
        let c_name = CString::new(file_name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in socket name"))?;

        // SAFETY: valid C strings and standard Linux open/openat/fstat/geteuid calls.
        let dir_raw = unsafe {
            libc::open(
                c_parent.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if dir_raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let _dir_fd = unsafe { OwnedFd::from_raw_fd(dir_raw) };

        let sock_raw = unsafe {
            libc::openat(
                dir_raw,
                c_name.as_ptr(),
                libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if sock_raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let sock_fd = unsafe { OwnedFd::from_raw_fd(sock_raw) };

        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(sock_fd.as_raw_fd(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bridge target is not a Unix socket",
            ));
        }
        let my_uid = unsafe { libc::geteuid() };
        if st.st_uid != my_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bridge socket is not owned by current user",
            ));
        }

        let proc_sock = format!("/proc/self/fd/{}", sock_fd.as_raw_fd());
        UnixStream::connect(&proc_sock)
    }

    #[cfg(not(target_os = "linux"))]
    {
        let c_name = CString::new(file_name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in socket name"))?;
        with_parent_cwd(parent, || {
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::lstat(c_name.as_ptr(), &mut st) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "bridge target is not a Unix socket",
                ));
            }
            let my_uid = unsafe { libc::geteuid() };
            if st.st_uid != my_uid {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "bridge socket is not owned by current user",
                ));
            }
            UnixStream::connect(Path::new(file_name))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;
    use rand::RngCore;
    use std::os::unix::fs::symlink;

    #[test]
    fn binds_and_connects_over_120_byte_path_and_refuses_symlink() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let base = std::env::temp_dir().join(format!(
            "bm-long-unix-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        let deep = base
            .join("aaaaaaaaaaaaaaaaaaaaaaaaaaaa")
            .join("bbbbbbbbbbbbbbbbbbbbbbbbbbbb")
            .join("cccccccccccccccccccccccccccc")
            .join("dddddddddddddddddddddddddddd");
        fs::create_dir_all(&deep).unwrap();
        let sock = deep.join("proxy.sock");
        assert!(sock.as_os_str().len() > 120, "path len={}", sock.as_os_str().len());

        let _listener = bind_unix_0600(&sock).unwrap();
        let _conn = connect_unix_nofollow(&sock).unwrap();

        let sym = deep.join("sym.sock");
        symlink(&sock, &sym).unwrap();
        assert!(
            connect_unix_nofollow(&sym).is_err(),
            "symlink target must be refused"
        );

        let _ = fs::remove_dir_all(&base);
    }
}
