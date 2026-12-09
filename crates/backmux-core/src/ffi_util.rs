//! Shared C FFI helpers: error buffer formatting, C string conversion, and
//! owned byte-buffer transfer.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use crate::vault::VaultError;

pub const BM_OK: c_int = 0;
pub const BM_ERR_INVALID_ARG: c_int = -1;
pub const BM_ERR_IO: c_int = -2;
pub const BM_ERR_DECRYPT: c_int = -3;
pub const BM_ERR_CORRUPT: c_int = -4;
pub const BM_ERR_MACHINE_ID: c_int = -5;
pub const BM_ERR_NOT_FOUND: c_int = -6;
pub const BM_ERR_INTERNAL: c_int = -7;

/// Maps a `VaultError` to its C status code.
pub fn status_of(err: &VaultError) -> c_int {
    match err {
        VaultError::InvalidArg(_) => BM_ERR_INVALID_ARG,
        VaultError::Io(_) => BM_ERR_IO,
        VaultError::DecryptionFailed => BM_ERR_DECRYPT,
        VaultError::Corrupt(_) => BM_ERR_CORRUPT,
        VaultError::MachineId(_) => BM_ERR_MACHINE_ID,
        VaultError::NotFound(_) => BM_ERR_NOT_FOUND,
        VaultError::Internal(_) => BM_ERR_INTERNAL,
    }
}

/// Clears the caller's error buffer to an empty NUL-terminated string.
///
/// # Safety
/// If `err` is non-null, it must point to at least `err_cap` writable bytes.
pub unsafe fn clear_error(err: *mut c_char, err_cap: usize) {
    if !err.is_null() && err_cap > 0 {
        *err = 0;
    }
}

/// Writes `msg` (truncated if needed) into `err[..err_cap]` with a trailing NUL.
///
/// # Safety
/// If `err` is non-null, it must point to at least `err_cap` writable bytes.
pub unsafe fn write_error(err: *mut c_char, err_cap: usize, msg: &str) {
    if err.is_null() || err_cap == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let max_copy = err_cap - 1;
    let mut n = bytes.len().min(max_copy);
    // Avoid splitting a multi-byte UTF-8 sequence when truncating.
    while n > 0 && !msg.is_char_boundary(n) {
        n -= 1;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), err.cast::<u8>(), n);
    *err.add(n) = 0;
}

/// Converts a C string pointer into a Rust `&str`.
///
/// # Safety
/// If `ptr` is non-null, it must point to a valid NUL-terminated C string.
pub unsafe fn cstr_to_str<'a>(ptr: *const c_char, label: &str) -> Result<&'a str, VaultError> {
    if ptr.is_null() {
        return Err(VaultError::InvalidArg(format!("{label} is null")));
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map_err(|_| VaultError::InvalidArg(format!("{label} is not valid UTF-8")))
}

/// Allocates a C string copy of `s` owned by the caller.
pub fn alloc_cstring(s: &str) -> Result<*mut c_char, VaultError> {
    CString::new(s)
        .map(CString::into_raw)
        .map_err(|_| VaultError::InvalidArg("string contains interior NUL byte".to_string()))
}

/// Converts an optional C string pointer into `Ok(None)` if NULL or empty,
/// `Ok(Some(String))` if non-empty valid UTF-8, or `Err((status, message))`.
///
/// # Safety
/// If `ptr` is non-null, it must point to a valid NUL-terminated C string.
pub unsafe fn opt_cstr(ptr: *const c_char, label: &str) -> Result<Option<String>, (c_int, String)> {
    if ptr.is_null() {
        return Ok(None);
    }
    let s = cstr_to_str(ptr, label).map_err(|e| (status_of(&e), e.to_string()))?;
    if s.is_empty() {
        Ok(None)
    } else {
        Ok(Some(s.to_string()))
    }
}

/// Runs an FFI closure returning a `c_int` status code, catching any unwind and
/// translating panics into `BM_ERR_INTERNAL`. Note: in release builds compiled
/// with `panic=abort`, `catch_unwind` is a dev/test safeguard only.
///
/// # Safety
/// `err` / `err_cap` must satisfy `write_error`'s safety contract.
pub unsafe fn ffi_catch_status<F>(err: *mut c_char, err_cap: usize, f: F) -> c_int
where
    F: FnOnce() -> c_int,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(rc) => rc,
        Err(_) => {
            write_error(err, err_cap, "internal error: unexpected panic in backmux-core");
            BM_ERR_INTERNAL
        }
    }
}

/// Runs an FFI closure returning a nullable pointer, catching any unwind and
/// returning NULL on panic.
///
/// # Safety
/// `err` / `err_cap` must satisfy `write_error`'s safety contract.
pub unsafe fn ffi_catch_ptr<T, F>(err: *mut c_char, err_cap: usize, f: F) -> *mut T
where
    F: FnOnce() -> *mut T,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(p) => p,
        Err(_) => {
            write_error(err, err_cap, "internal error: unexpected panic in backmux-core");
            ptr::null_mut()
        }
    }
}

/// Runs an FFI closure returning `T`, returning `fallback` if a panic occurs.
pub fn ffi_catch_val<T, F>(fallback: T, f: F) -> T
where
    F: FnOnce() -> T,
{
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Runs a void FFI closure, swallowing any panic so unwinding never crosses FFI.
pub fn ffi_catch_void<F>(f: F)
where
    F: FnOnce(),
{
    let _ = catch_unwind(AssertUnwindSafe(f));
}

/// Transfers ownership of `bytes` to C (`*out_buf` and `*out_len`).
/// An empty vector sets `*out_buf = NULL` and `*out_len = 0`.
///
/// # Safety
/// `out_buf` and `out_len` must be valid, non-null writable pointers.
pub unsafe fn write_owned_bytes(bytes: Vec<u8>, out_buf: *mut *mut u8, out_len: *mut usize) {
    if bytes.is_empty() {
        *out_buf = ptr::null_mut();
        *out_len = 0;
        return;
    }
    let mut boxed = bytes.into_boxed_slice();
    let len = boxed.len();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    *out_buf = ptr;
    *out_len = len;
}
