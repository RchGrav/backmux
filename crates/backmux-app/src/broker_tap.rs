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
pub unsafe extern "C" fn bm_broker_tap_backpressured(tap: *const BrokerTap) -> bool {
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
pub unsafe extern "C" fn bm_broker_tap_reports(tap: *mut BrokerTap, data: *const u8, len: usize) {
    if let Some(t) = tap.as_ref() {
        if !data.is_null() && len >= 6 {
            t.observe_reports(std::slice::from_raw_parts(data, len));
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_push_resize(tap: *mut BrokerTap, rows: u16, cols: u16) {
    if let Some(t) = tap.as_ref() {
        t.push_resize(rows, cols);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_record(
    tap: *mut BrokerTap,
    log: *const c_char,
    origin: u64,
) -> bool {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    if log.is_null() {
        return false;
    }
    let path = Path::new(OsStr::from_bytes(CStr::from_ptr(log).to_bytes())).with_extension("pinot");
    tap.as_ref().is_some_and(|t| t.start_recording(&path, origin).is_ok())
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_push_exit(tap: *mut BrokerTap, exit_code: i32) -> bool {
    tap.as_ref().is_some_and(|t| t.push_exit(exit_code))
}

unsafe fn write_tuple(
    tup: (u16, u16, u32, u32, u8),
    out_rows: *mut u16,
    out_cols: *mut u16,
    out_epoch: *mut u32,
    out_rev: *mut u32,
    out_flags: *mut u8,
) {
    if !out_rows.is_null() {
        *out_rows = tup.0;
    }
    if !out_cols.is_null() {
        *out_cols = tup.1;
    }
    if !out_epoch.is_null() {
        *out_epoch = tup.2;
    }
    if !out_rev.is_null() {
        *out_rev = tup.3;
    }
    if !out_flags.is_null() {
        *out_flags = tup.4;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_console_attach(
    tap: *mut BrokerTap,
    out_rows: *mut u16,
    out_cols: *mut u16,
    out_epoch: *mut u32,
    out_rev: *mut u32,
    out_flags: *mut u8,
) {
    if let Some(t) = tap.as_ref() {
        write_tuple(t.console_attach(), out_rows, out_cols, out_epoch, out_rev, out_flags);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_console_detach(tap: *mut BrokerTap) {
    if let Some(t) = tap.as_ref() {
        t.console_detach();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_console_set_fit(tap: *mut BrokerTap) -> u32 {
    tap.as_ref().map_or(0, BrokerTap::console_set_fit)
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_begin_console_propose(
    tap: *mut BrokerTap,
    rows: u16,
    cols: u16,
    epoch: u32,
    req_id: u32,
    out_ticket: *mut u64,
) -> bool {
    let Some(t) = tap.as_ref() else {
        return true;
    };
    if let Some(tk) = t.begin_console_propose(rows, cols, epoch, req_id) {
        if !out_ticket.is_null() {
            *out_ticket = tk;
        }
        true
    } else {
        false
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_begin_fixed_resize(
    tap: *mut BrokerTap,
    rows: u16,
    cols: u16,
    out_ticket: *mut u64,
) -> bool {
    let Some(t) = tap.as_ref() else {
        return true;
    };
    if let Some(tk) = t.begin_fixed_resize(rows, cols) {
        if !out_ticket.is_null() {
            *out_ticket = tk;
        }
        true
    } else {
        false
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_complete_resize(
    tap: *mut BrokerTap,
    ticket_id: u64,
    ok: bool,
    actual_rows: u16,
    actual_cols: u16,
    source_seq: u64,
    err_msg: *const c_char,
) {
    let Some(t) = tap.as_ref() else {
        return;
    };
    let err = if err_msg.is_null() {
        None
    } else {
        CStr::from_ptr(err_msg).to_str().ok().map(str::to_owned)
    };
    t.complete_resize(ticket_id, ok, actual_rows, actual_cols, source_seq, err);
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_query_state(
    tap: *const BrokerTap,
    out_rows: *mut u16,
    out_cols: *mut u16,
    out_epoch: *mut u32,
    out_rev: *mut u32,
    out_flags: *mut u8,
) {
    if let Some(t) = tap.as_ref() {
        write_tuple(t.query_console_tuple(), out_rows, out_cols, out_epoch, out_rev, out_flags);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_broker_tap_state_json(
    tap: *const BrokerTap,
    buf: *mut c_char,
    cap: usize,
) -> usize {
    let Some(t) = tap.as_ref() else {
        return 0;
    };
    let Ok(json) = serde_json::to_string(&t.size_state()) else {
        return 0;
    };
    if buf.is_null() || cap == 0 {
        return json.len();
    }
    let n = json.len().min(cap - 1);
    ptr::copy_nonoverlapping(json.as_ptr().cast::<c_char>(), buf, n);
    *buf.add(n) = 0;
    n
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
        TapPeek::Resize {
            ticket_id,
            rows,
            cols,
            by_agent,
        } => {
            if !kind.is_null() {
                *kind = 2;
            }
            if !a.is_null() {
                *a = rows;
            }
            if !b.is_null() {
                *b = cols;
            }
            if !buf.is_null() && cap >= 9 {
                ptr::copy_nonoverlapping(ticket_id.to_le_bytes().as_ptr(), buf, 8);
                *buf.add(8) = u8::from(by_agent);
                if !out_len.is_null() {
                    *out_len = 9;
                }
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
        TapPeek::SyncState => {
            if !kind.is_null() {
                *kind = 4;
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
