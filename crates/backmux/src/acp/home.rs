//! Unified home-directory resolution for Rust callers.
//!
//! 1. Uses `HOME` when set, refusing empty or relative values.
//! 2. Falls back to `getpwuid_r(geteuid())` only when `HOME` is unset.
//!
//! Security: never redirects root (`geteuid() == 0`) to `SUDO_USER`'s
//! user-writable home for policies, MCP registry, caches, or bridge binaries.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

/// Resolves the effective user's absolute home directory (never using
/// `SUDO_USER`'s writable home when running as root).
pub fn resolve_home_dir() -> Result<PathBuf, String> {
    let env_home = std::env::var_os("HOME");
    resolve_home_from(env_home.as_deref(), || {
        passwd_home_for_uid(unsafe { libc::geteuid() })
    })
}

/// Pure testable implementation of [`resolve_home_dir`].
pub fn resolve_home_from(
    env_home: Option<&OsStr>,
    passwd_fallback: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(raw) = env_home {
        if raw.is_empty() {
            return Err("HOME must not be empty.".into());
        }
        let p = PathBuf::from(raw);
        if !p.is_absolute() {
            return Err(format!("HOME must be an absolute path: {}", p.display()));
        }
        return Ok(p);
    }
    match passwd_fallback() {
        Some(p) if !p.as_os_str().is_empty() && p.is_absolute() => Ok(p),
        _ => Err("Cannot determine an absolute home directory (HOME is unset).".into()),
    }
}

fn passwd_home_for_uid(uid: libc::uid_t) -> Option<PathBuf> {
    let mut buf_len = match unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) } {
        n if n > 0 => n as usize,
        _ => 16_384,
    };
    for _ in 0..4 {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buf = vec![0u8; buf_len];
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut res,
            )
        };
        if rc == libc::ERANGE {
            buf_len = buf_len.saturating_mul(2);
            continue;
        }
        if rc != 0 || res.is_null() {
            return None;
        }
        let pwd = unsafe { pwd.assume_init() };
        if pwd.pw_dir.is_null() {
            return None;
        }
        let bytes = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_bytes();
        if bytes.is_empty() {
            return None;
        }
        return Some(PathBuf::from(OsStr::from_bytes(bytes)));
    }
    None
}
