//! C-ABI adapter for `backmux::holder::broker_tap::BrokerTap`.
#![cfg(unix)]

use backmux::holder::broker_tap::{BrokerTap, TapPeek};
use libc::{c_char, c_int};
use std::ffi::CStr;
use std::path::Path;
use std::ptr;

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_open(
    sock_path: *const c_char,
    rows: u16,
    cols: u16,
    is_pty: bool,
) -> *mut BrokerTap {
    if sock_path.is_null() {
        return ptr::null_mut();
    }
    let Ok(s) = CStr::from_ptr(sock_path).to_str() else {
        return ptr::null_mut();
    };
    match BrokerTap::open(Path::new(s), rows, cols, is_pty) {
        Ok(tap) => Box::into_raw(Box::new(tap)),
        Err(_) => ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_backpressured(tap:*const BrokerTap)->bool{
    tap.as_ref().is_some_and(BrokerTap::backpressured)
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_fd(tap: *const BrokerTap) -> c_int {
    tap.as_ref().map_or(-1, BrokerTap::action_fd)
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_push_output(
    tap: *mut BrokerTap,
    masked_bytes: *const u8,
    len: usize,
) {
    if let Some(t) = tap.as_ref() {
        if !masked_bytes.is_null() && len > 0 {
            t.push_output(std::slice::from_raw_parts(masked_bytes, len));
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_reports(tap: *mut BrokerTap, data: *const u8, len:usize) {
    if let Some(t)=tap.as_ref() {
        if !data.is_null() && len>=6 { t.observe_reports(std::slice::from_raw_parts(data,len)); }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_push_resize(tap: *mut BrokerTap, rows: u16, cols: u16) {
    if let Some(t) = tap.as_ref() {
        t.push_resize(rows, cols);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_record(tap:*mut BrokerTap,log:*const c_char,origin:u64)->bool{
    use std::{ffi::OsStr,os::unix::ffi::OsStrExt};
    if log.is_null(){return false}
    let path=Path::new(OsStr::from_bytes(CStr::from_ptr(log).to_bytes())).with_extension("pinot");
    tap.as_ref().is_some_and(|t|t.start_recording(&path,origin).is_ok())
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_flush(tap: *mut BrokerTap) -> bool {
    tap.as_ref().is_some_and(BrokerTap::flush)
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_push_exit(tap: *mut BrokerTap, exit_code: i32)->bool {
    tap.as_ref().is_some_and(|t|t.push_exit(exit_code))
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_peek_action(
    tap: *mut BrokerTap,
    kind: *mut u8,
    a: *mut u16,
    b: *mut u16,
    buf: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> c_int {
    let Some(t) = tap.as_ref() else {
        return 0;
    };
    let Some(act) = t.peek_action(cap) else {
        return 0;
    };
    if !out_len.is_null() {
        *out_len = 0;
    }
    match act {
        TapPeek::Input(bytes) => {
            let n = bytes.len().min(cap);
            if !kind.is_null() {
                *kind = 1;
            }
            if !buf.is_null() && n > 0 {
                ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n);
            }
            if !out_len.is_null() {
                *out_len = n;
            }
        }
        TapPeek::Resize { rows, cols } => {
            if !kind.is_null() {
                *kind = 2;
            }
            if !a.is_null() {
                *a = rows;
            }
            if !b.is_null() {
                *b = cols;
            }
        }
        TapPeek::Signal(sig) => {
            if !kind.is_null() {
                *kind = 3;
            }
            if !a.is_null() {
                *a = u16::from(sig);
            }
        }
    }
    1
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_consume_action(tap: *mut BrokerTap, consumed_bytes: usize) {
    if let Some(t) = tap.as_ref() {
        t.consume_action(consumed_bytes);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_close(tap: *mut BrokerTap) {
    if !tap.is_null() {
        drop(Box::from_raw(tap));
    }
}
