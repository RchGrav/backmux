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
fn cleanup_short_sock_pointer_file(path: &Path) {
    if let Ok(md) = fs::symlink_metadata(path) {
        if md.is_file() && md.len() < 256 {
            if let Ok(data) = fs::read(path) {
                if let Ok((tp, _, _)) = parse_sock_pointer(&data) {
                    if let Some(dir) = tp.parent() {
                        let is_bmpx = dir
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.starts_with("bmpx."));
                        if is_bmpx {
                            if let Ok(dst) = lstat_path(dir) {
                                if (dst.st_mode & libc::S_IFMT) == libc::S_IFDIR
                                    && dst.st_uid == unsafe { libc::geteuid() }
                                {
                                    let _ = fs::remove_dir_all(dir);
                                }
                            }
                        }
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

    #[test]
    fn short_sock_pointer_verifies_dir_mode_owner_and_dev_ino() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let dir = std::env::temp_dir().join(format!(
            "bmpx.{}.{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let sock = dir.join("s");
        let _listener = UnixListener::bind(&sock).unwrap();
        let st = lstat_path(&sock).unwrap();

        let payload = format_sock_pointer(&sock, st.st_dev as u64, st.st_ino as u64);
        let (parsed, dev, ino) = parse_sock_pointer(&payload).unwrap();
        assert_eq!(parsed, sock);
        assert_eq!(dev, st.st_dev as u64);
        assert_eq!(ino, st.st_ino as u64);

        verify_short_sock_dir_and_target(&dir, &sock, dev, ino).unwrap();
        assert!(verify_short_sock_dir_and_target(&dir, &sock, dev, ino ^ 1).is_err());
        assert!(verify_short_sock_dir_and_target(&dir, &sock, dev ^ 1, ino).is_err());

        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(verify_short_sock_dir_and_target(&dir, &sock, dev, ino).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_short_sock_pointer_leaves_zero_bmpx_dirs() {
        let mut r = [0u8; 8];
        OsRng.fill_bytes(&mut r);
        let root = std::env::temp_dir().join(format!(
            "bm-bmpx-gc-{}-{:016x}",
            std::process::id(),
            u64::from_le_bytes(r)
        ));
        let user_tmp = root.join("utmp");
        let sb_dir = root.join("sb");
        fs::create_dir_all(&user_tmp).unwrap();
        fs::create_dir_all(sb_dir.join("bridge")).unwrap();

        let count_bmpx = || -> usize {
            fs::read_dir(&user_tmp)
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("bmpx.")))
                .count()
        };
        assert_eq!(count_bmpx(), 0);

        for (name, ptr) in [
            ("bmpx.proxy1", sb_dir.join("bridge").join("proxy.sock")),
            ("bmpx.ctl001", sb_dir.join("ctl.sock")),
        ] {
            let d = user_tmp.join(name);
            fs::create_dir_all(&d).unwrap();
            fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
            let s = d.join("s");
            let _l = UnixListener::bind(&s).unwrap();
            let st = lstat_path(&s).unwrap();
            fs::write(&ptr, format_sock_pointer(&s, st.st_dev as u64, st.st_ino as u64)).unwrap();
        }
        assert_eq!(count_bmpx(), 2);

        cleanup_short_sock_pointer_file(&sb_dir.join("bridge").join("proxy.sock"));
        cleanup_short_sock_pointer_file(&sb_dir.join("ctl.sock"));
        assert_eq!(count_bmpx(), 0, "expected 0 leftover bmpx.* dirs after cleanup");

        let _ = fs::remove_dir_all(&root);
    }
}
