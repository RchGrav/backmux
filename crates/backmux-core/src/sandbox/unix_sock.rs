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
#[cfg(target_os = "linux")]
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

#[cfg(not(target_os = "linux"))]
const MAX_DIRECT_SUN_PATH: usize = 100;

#[allow(dead_code)]
fn format_sock_pointer(sock_path: &Path, dev: u64, ino: u64) -> Vec<u8> {
    let mut out = sock_path.as_os_str().as_bytes().to_vec();
    out.extend_from_slice(format!("\n{dev}\n{ino}\n").as_bytes());
    out
}

#[allow(dead_code)]
fn parse_sock_pointer(data: &[u8]) -> io::Result<(PathBuf, u64, u64)> {
    let text = std::str::from_utf8(data)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid socket pointer"))?;
    let mut lines = text.lines();
    let path_s = lines
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing socket path"))?;
    let dev: u64 = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing socket dev"))?
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid socket dev"))?;
    let ino: u64 = lines
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing socket ino"))?
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid socket ino"))?;
    Ok((PathBuf::from(path_s), dev, ino))
}

#[allow(dead_code)]
fn lstat_path(path: &Path) -> io::Result<libc::stat> {
    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in socket path"))?;
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::lstat(c_path.as_ptr(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

#[allow(dead_code)]
fn verify_short_sock_dir_and_target(
    tdir: &Path,
    sock_path: &Path,
    expected_dev: u64,
    expected_ino: u64,
) -> io::Result<()> {
    let my_uid = unsafe { libc::geteuid() };
    let dst = lstat_path(tdir)?;
    if (dst.st_mode & libc::S_IFMT) != libc::S_IFDIR {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "short socket parent is not a directory",
        ));
    }
    if dst.st_uid != my_uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "short socket dir is not owned by current user",
        ));
    }
    if (dst.st_mode & 0o777) != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "short socket dir is not private 0700",
        ));
    }
    let sst = lstat_path(sock_path)?;
    if (sst.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bridge target is not a Unix socket",
        ));
    }
    if sst.st_uid != my_uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bridge socket is not owned by current user",
        ));
    }
    if (sst.st_dev as u64) != expected_dev || (sst.st_ino as u64) != expected_ino {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bridge socket device/inode mismatch",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn short_sock_base_dir() -> io::Result<PathBuf> {
    let mut buf = vec![0u8; 256];
    // SAFETY: buf is a valid writable buffer of length buf.len().
    let n = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            buf.as_mut_ptr().cast(),
            buf.len(),
        )
    };
    if n == 0 || n > buf.len() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            "confstr(_CS_DARWIN_USER_TEMP_DIR) failed",
        ));
    }
    let raw = &buf[..n - 1];
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(raw)))
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos")))]
fn short_sock_base_dir() -> io::Result<PathBuf> {
    Ok(std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir))
}

#[cfg(not(target_os = "linux"))]
fn mkdtemp_short_sock_dir() -> io::Result<PathBuf> {
    let base = short_sock_base_dir()?;
    let mut tmpl = base.as_os_str().as_bytes().to_vec();
    while tmpl.len() > 1 && tmpl.last() == Some(&b'/') {
        tmpl.pop();
    }
    tmpl.extend_from_slice(b"/bmpx.XXXXXX\0");
    // SAFETY: tmpl is a mutable NUL-terminated buffer ending in XXXXXX.
    let ptr = unsafe { libc::mkdtemp(tmpl.as_mut_ptr().cast()) };
    if ptr.is_null() {
        return Err(io::Error::last_os_error());
    }
    tmpl.pop(); // drop trailing NUL
    let dir = PathBuf::from(std::ffi::OsStr::from_bytes(&tmpl));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

#[cfg(not(target_os = "linux"))]
fn verify_owned_socket(sock_path: &Path) -> io::Result<()> {
    let st = lstat_path(sock_path)?;
    if (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bridge target is not a Unix socket",
        ));
    }
    if st.st_uid != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "bridge socket is not owned by current user",
        ));
    }
    Ok(())
}

#[allow(dead_code)]
fn remove_bmpx_dir_if_owned(dir: &Path) {
    let is_bmpx = dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("bmpx."));
    if !is_bmpx {
        return;
    }
    if let Ok(dst) = lstat_path(dir) {
        if (dst.st_mode & libc::S_IFMT) == libc::S_IFDIR
            && dst.st_uid == unsafe { libc::geteuid() }
        {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

#[allow(dead_code)]
fn cleanup_short_sock_pointer_file(path: &Path) {
    if let Ok(md) = fs::symlink_metadata(path) {
        if md.is_file() && md.len() < 256 {
            if let Ok(data) = fs::read(path) {
                if let Ok((tp, _, _)) = parse_sock_pointer(&data) {
                    if let Some(dir) = tp.parent() {
                        remove_bmpx_dir_if_owned(dir);
                    }
                }
            }
        }
    }
}

/// Cleans up any short `bmpx.*` socket directory referenced by `path` on
/// non-Linux platforms before `sandbox_dir` is removed.
pub fn cleanup_short_sock_target(path: &Path) {
    #[cfg(not(target_os = "linux"))]
    cleanup_short_sock_pointer_file(path);
    #[cfg(target_os = "linux")]
    let _ = path;
}

/// Drops `listener` and removes any backing `/tmp/bmpx.*` directory from its
/// bound socket address even if the sandbox pointer file was already removed.
pub fn close_and_cleanup_unix_listener(listener: UnixListener) {
    #[cfg(not(target_os = "linux"))]
    let bmpx = listener
        .local_addr()
        .ok()
        .and_then(|a| a.as_pathname()?.parent().map(Path::to_path_buf));
    drop(listener);
    #[cfg(not(target_os = "linux"))]
    if let Some(dir) = bmpx {
        remove_bmpx_dir_if_owned(&dir);
    }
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
    let listener = {
        let _ = (parent, file_name);
        if path.as_os_str().len() <= MAX_DIRECT_SUN_PATH {
            let l = UnixListener::bind(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            l
        } else {
            let short_dir = mkdtemp_short_sock_dir()?;
            let short_sock = short_dir.join("s");
            let l = match UnixListener::bind(&short_sock) {
                Ok(l) => l,
                Err(e) => {
                    let _ = fs::remove_dir_all(&short_dir);
                    return Err(e);
                }
            };
            if let Err(e) = fs::set_permissions(&short_sock, fs::Permissions::from_mode(0o600))
                .and_then(|_| lstat_path(&short_sock))
                .and_then(|st| {
                    let payload =
                        format_sock_pointer(&short_sock, st.st_dev as u64, st.st_ino as u64);
                    fs::write(path, payload)
                })
                .and_then(|_| fs::set_permissions(path, fs::Permissions::from_mode(0o600)))
            {
                let _ = fs::remove_dir_all(&short_dir);
                return Err(e);
            }
            l
        }
    };

    #[cfg(target_os = "linux")]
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
        let _ = (parent, file_name);
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "NUL in socket path"))?;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::lstat(c_path.as_ptr(), &mut st) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let my_uid = unsafe { libc::geteuid() };
        if st.st_uid != my_uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "bridge socket is not owned by current user",
            ));
        }
        if (st.st_mode & libc::S_IFMT) == libc::S_IFREG && st.st_size > 0 && st.st_size < 256 {
            let data = fs::read(path)?;
            let (tp, expected_dev, expected_ino) = parse_sock_pointer(&data)?;
            let Some(tdir) = tp.parent() else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid socket target",
                ));
            };
            verify_short_sock_dir_and_target(tdir, &tp, expected_dev, expected_ino)?;
            return UnixStream::connect(&tp);
        }
        verify_owned_socket(path)?;
        UnixStream::connect(path)
    }
}

#[cfg(test)]
#[path = "unix_sock_tests.rs"]
mod tests;
