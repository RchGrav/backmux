//! C ABI exports for OAuth URL validation, local browser launch, and
//! loopback OAuth relay sessions (`bm_oauth_*`).

use std::os::raw::{c_char, c_int, c_void};
use std::ptr;
use std::slice;
use std::sync::Arc;
use std::time::Duration;

use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_ptr, ffi_catch_status, ffi_catch_val, ffi_catch_void,
    status_of, write_error, BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK,
};
use crate::oauth::browser::{open_browser, BrowserStatus};
use crate::oauth::tunnel::TunnelSink;
use crate::oauth::{validate_oauth_url, OAuthError, RelaySession, DEFAULT_RELAY_TIMEOUT};

pub const BM_BROWSER_LAUNCHED: c_int = 0;
pub const BM_BROWSER_FALLBACK: c_int = 1;

/// C callback table bridging local OAuth connections to the remote tunnel
/// (`SHIM_TCP_OPEN` / `SHIM_TCP_DATA` / `SHIM_TCP_CLOSE`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct bm_oauth_callbacks_t {
    pub ctx: *mut c_void,
    pub on_open: Option<unsafe extern "C" fn(ctx: *mut c_void, conn_id: u32, port: u16)>,
    pub on_data:
        Option<unsafe extern "C" fn(ctx: *mut c_void, conn_id: u32, data: *const u8, len: usize)>,
    pub on_close: Option<unsafe extern "C" fn(ctx: *mut c_void, conn_id: u32)>,
}

/// Opaque C handle to an active OAuth loopback relay session.
#[repr(C)]
pub struct bm_oauth_relay_t {
    inner: RelaySession,
}

struct CAbiTunnelSink {
    cb: bm_oauth_callbacks_t,
}

// SAFETY: The C caller contract in `backmux_core.h` requires `ctx` and all
// callbacks to be safe for invocation from the relay background threads until
// `bm_oauth_relay_stop` returns.
unsafe impl Send for CAbiTunnelSink {}
unsafe impl Sync for CAbiTunnelSink {}

impl TunnelSink for CAbiTunnelSink {
    fn on_open(&self, conn_id: u32, port: u16) {
        if let Some(f) = self.cb.on_open {
            unsafe { f(self.cb.ctx, conn_id, port) };
        }
    }

    fn on_data(&self, conn_id: u32, data: &[u8]) {
        if let Some(f) = self.cb.on_data {
            unsafe { f(self.cb.ctx, conn_id, data.as_ptr(), data.len()) };
        }
    }

    fn on_close(&self, conn_id: u32) {
        if let Some(f) = self.cb.on_close {
            unsafe { f(self.cb.ctx, conn_id) };
        }
    }
}

fn oauth_status(err: &OAuthError) -> c_int {
    match err {
        OAuthError::InvalidUrl(_) => BM_ERR_INVALID_ARG,
        OAuthError::BindFailed(_) | OAuthError::Io(_) | OAuthError::Closed => BM_ERR_IO,
    }
}

/// # Safety
/// `url` must be a valid C string; `out_port` and `err` (if non-null) must be writable.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_validate_url(
    url: *const c_char,
    out_port: *mut u16,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_port.is_null() {
            *out_port = 0;
        }
        let url_str = match cstr_to_str(url, "url") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        match validate_oauth_url(url_str) {
            Ok(validated) => {
                if !out_port.is_null() {
                    *out_port = validated.redirect_port;
                }
                BM_OK
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                oauth_status(&e)
            }
        }
    })
}

/// # Safety
/// `url` must be a valid C string; `out_status` and `err` (if non-null) must be writable.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_open_browser(
    url: *const c_char,
    out_status: *mut c_int,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_status.is_null() {
            *out_status = BM_BROWSER_FALLBACK;
        }
        let url_str = match cstr_to_str(url, "url") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        if let Err(e) = validate_oauth_url(url_str) {
            write_error(err, err_cap, &e.to_string());
            return oauth_status(&e);
        }
        match open_browser(url_str) {
            BrowserStatus::Launched => {
                if !out_status.is_null() {
                    *out_status = BM_BROWSER_LAUNCHED;
                }
                BM_OK
            }
            BrowserStatus::Fallback { reason } => {
                if !out_status.is_null() {
                    *out_status = BM_BROWSER_FALLBACK;
                }
                write_error(err, err_cap, &reason);
                BM_OK
            }
        }
    })
}

/// # Safety
/// `url`, `callbacks`, and optional output pointers must satisfy `backmux_core.h` lifetime rules.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_relay_start(
    url: *const c_char,
    callbacks: *const bm_oauth_callbacks_t,
    timeout_secs: u32,
    launch_browser: c_int,
    out_browser_status: *mut c_int,
    err: *mut c_char,
    err_cap: usize,
) -> *mut bm_oauth_relay_t {
    ffi_catch_ptr(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_browser_status.is_null() {
            *out_browser_status = BM_BROWSER_FALLBACK;
        }
        if callbacks.is_null() {
            write_error(err, err_cap, "invalid argument: callbacks is null");
            return ptr::null_mut();
        }
        let url_str = match cstr_to_str(url, "url") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return ptr::null_mut();
            }
        };

        let timeout = if timeout_secs == 0 {
            DEFAULT_RELAY_TIMEOUT
        } else {
            Duration::from_secs(u64::from(timeout_secs))
        };
        let sink: Arc<dyn TunnelSink> = Arc::new(CAbiTunnelSink { cb: *callbacks });

        match RelaySession::start(url_str, sink, timeout, launch_browser != 0) {
            Ok((inner, status)) => {
                match status {
                    BrowserStatus::Launched => {
                        if !out_browser_status.is_null() {
                            *out_browser_status = BM_BROWSER_LAUNCHED;
                        }
                    }
                    BrowserStatus::Fallback { reason } => {
                        if !out_browser_status.is_null() {
                            *out_browser_status = BM_BROWSER_FALLBACK;
                        }
                        write_error(err, err_cap, &reason);
                    }
                }
                Box::into_raw(Box::new(bm_oauth_relay_t { inner }))
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                ptr::null_mut()
            }
        }
    })
}

/// # Safety
/// `relay` must be NULL or a live handle returned by `bm_oauth_relay_start`.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_relay_port(relay: *const bm_oauth_relay_t) -> u16 {
    ffi_catch_val(0, || {
        if relay.is_null() {
            return 0;
        }
        (*relay).inner.local_port()
    })
}

/// # Safety
/// `relay`, `data` (when `len > 0`), and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_relay_send(
    relay: *mut bm_oauth_relay_t,
    conn_id: u32,
    data: *const u8,
    len: usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if relay.is_null() {
            write_error(err, err_cap, "invalid argument: relay is null");
            return BM_ERR_INVALID_ARG;
        }
        if len > 0 && data.is_null() {
            write_error(err, err_cap, "invalid argument: data is null");
            return BM_ERR_INVALID_ARG;
        }
        let bytes = if len == 0 {
            &[]
        } else {
            slice::from_raw_parts(data, len)
        };
        match (*relay).inner.send_remote_data(conn_id, bytes) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                oauth_status(&e)
            }
        }
    })
}

/// # Safety
/// `relay` must be NULL or a live handle returned by `bm_oauth_relay_start`.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_relay_close_conn(relay: *mut bm_oauth_relay_t, conn_id: u32) {
    ffi_catch_void(|| {
        if !relay.is_null() {
            (*relay).inner.close_remote_conn(conn_id);
        }
    });
}

/// # Safety
/// `relay` must be NULL or a live handle returned by `bm_oauth_relay_start`.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_relay_is_expired(relay: *const bm_oauth_relay_t) -> c_int {
    ffi_catch_val(1, || {
        if relay.is_null() {
            return 1;
        }
        c_int::from((*relay).inner.is_expired())
    })
}

/// # Safety
/// `relay` must be NULL or a handle returned by `bm_oauth_relay_start`, stopped at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_oauth_relay_stop(relay: *mut bm_oauth_relay_t) {
    ffi_catch_void(|| {
        if !relay.is_null() {
            let session = Box::from_raw(relay);
            session.inner.shutdown();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn c_abi_oauth_validate_and_relay_lifecycle() {
        let mut err = [0 as c_char; 256];
        let mut port: u16 = 0;

        let bad = CString::new("http://example.com/auth?redirect_uri=http://127.0.0.1:8080/cb")
            .unwrap();
        unsafe {
            assert_eq!(
                bm_oauth_validate_url(bad.as_ptr(), &mut port, err.as_mut_ptr(), err.len()),
                BM_ERR_INVALID_ARG
            );
            assert_eq!(port, 0);
        }

        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let free_port = probe.local_addr().unwrap().port();
        drop(probe);

        let good = CString::new(format!(
            "https://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A{free_port}%2Fcb"
        ))
        .unwrap();

        unsafe extern "C" fn on_open(ctx: *mut c_void, conn_id: u32, _port: u16) {
            let counter = &*(ctx as *const AtomicU32);
            counter.store(conn_id, Ordering::SeqCst);
        }

        let opened = AtomicU32::new(0);
        let cb = bm_oauth_callbacks_t {
            ctx: (&opened as *const AtomicU32) as *mut c_void,
            on_open: Some(on_open),
            on_data: None,
            on_close: None,
        };

        unsafe {
            assert_eq!(
                bm_oauth_validate_url(good.as_ptr(), &mut port, err.as_mut_ptr(), err.len()),
                BM_OK
            );
            assert_eq!(port, free_port);

            let mut bstatus: c_int = -1;
            let relay = bm_oauth_relay_start(
                good.as_ptr(),
                &cb,
                5,
                0,
                &mut bstatus,
                err.as_mut_ptr(),
                err.len(),
            );
            assert!(!relay.is_null());
            assert_eq!(bm_oauth_relay_port(relay), free_port);
            assert_eq!(bm_oauth_relay_is_expired(relay), 0);
            assert_eq!(bstatus, BM_BROWSER_FALLBACK);
            bm_oauth_relay_stop(relay);
        }
    }
}
