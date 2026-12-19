//! C ABI entry points for delivering messages to ACP brokers and reading their
//! durable message queues (`bm_acp_msg_*`, `bm_acp_queue_*`).

#![allow(non_camel_case_types)]

use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::path::Path;
use std::slice;

use serde_json::Value;

use crate::acp::msg_client::{send_or_queue_msg, MsgSendOutcome, MsgSendRequest};
use crate::acp::queue::{has_pending_queued_msgs, published_messages, MsgState};
use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_status, ffi_catch_val, opt_cstr, status_of, write_error,
    BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK,
};

pub const BM_ACP_MSG_SENT: c_int = 0;
pub const BM_ACP_MSG_QUEUED: c_int = 1;
pub const BM_ACP_MSG_QUEUED_DOWN: c_int = 2;
pub const BM_ACP_MSG_QUEUE_FULL: c_int = 3;
pub const BM_ACP_MSG_QUEUED_TIMEOUT: c_int = 4;

#[repr(C)]
pub struct bm_acp_msg_req_t {
    pub store_dir: *const c_char,
    pub id: *const c_char,
    pub text: *const c_char,
    pub text_len: usize,
    pub from: *const c_char,
    pub from_id: *const c_char,
    pub is_operator: c_int,
    pub want_reply: c_int,
    pub payload_json: *const c_char,
}

#[repr(C)]
pub struct bm_acp_msg_res_t {
    pub status: c_int,
    pub id: [c_char; 16],
    pub position: u32,
    pub reason: [c_char; 128],
}

pub type bm_acp_queued_cb_t = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        id: *const c_char,
        ts_secs: i64,
        from: *const c_char,
        status: *const c_char,
        error_msg: *const c_char,
        text: *const c_char,
        text_len: usize,
    ),
>;

fn copy_c_buf(dst: &mut [c_char], src: &str) {
    dst.fill(0);
    if dst.is_empty() {
        return;
    }
    let bytes = src.as_bytes();
    let n = bytes.len().min(dst.len() - 1);
    for (i, &b) in bytes.iter().take(n).enumerate() {
        dst[i] = if b == 0 { b'?' as c_char } else { b as c_char };
    }
}

/// Sends a message to an ACP broker over `<store_dir>/console/<id>.acp.sock`,
/// or enqueues it directly into `<msg_dir>/<id>.acp.queue` when the broker is
/// not running.
///
/// # Safety
/// `req`, `out`, their non-null string fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_msg_send(
    req: *const bm_acp_msg_req_t,
    out: *mut bm_acp_msg_res_t,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if req.is_null() || out.is_null() {
            write_error(err, err_cap, "invalid argument: req or out is null");
            return BM_ERR_INVALID_ARG;
        }
        let r = &*req;
        let out_ref = &mut *out;
        out_ref.status = BM_ACP_MSG_SENT;
        out_ref.id.fill(0);
        out_ref.position = 0;
        out_ref.reason.fill(0);

        let store_dir = match cstr_to_str(r.store_dir, "store_dir") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let broker_id = match cstr_to_str(r.id, "id") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        if r.text.is_null() && r.text_len > 0 {
            write_error(err, err_cap, "invalid argument: text is null");
            return BM_ERR_INVALID_ARG;
        }
        let text_bytes = if r.text_len == 0 {
            &[][..]
        } else {
            slice::from_raw_parts(r.text as *const u8, r.text_len)
        };
        let text = String::from_utf8_lossy(text_bytes).into_owned();
        let from = match opt_cstr(r.from, "from") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let from_id = match opt_cstr(r.from_id, "from_id") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let payload = match opt_cstr(r.payload_json, "payload_json") {
            Ok(Some(raw)) => match serde_json::from_str::<Value>(&raw) {
                Ok(v) if v.is_object() => Some(v),
                Ok(_) => {
                    write_error(err, err_cap, "payload_json must be a JSON object");
                    return BM_ERR_INVALID_ARG;
                }
                Err(e) => {
                    write_error(err, err_cap, &format!("invalid payload_json: {e}"));
                    return BM_ERR_INVALID_ARG;
                }
            },
            Ok(None) => None,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        let send_req = MsgSendRequest {
            text,
            from,
            from_id,
            operator: r.is_operator != 0,
            reply: r.want_reply != 0,
            payload,
        };
        match send_or_queue_msg(Path::new(store_dir), broker_id, &send_req) {
            Ok(MsgSendOutcome::Unconfirmed) => {
                write_error(err, err_cap, "Delivery is uncertain. Check the message history before sending again.");
                BM_ERR_IO
            }
            Ok(MsgSendOutcome::Sent { id }) => {
                out_ref.status = BM_ACP_MSG_SENT;
                copy_c_buf(&mut out_ref.id, &id);
                BM_OK
            }
            Ok(MsgSendOutcome::Queued { id, position, reason }) => {
                out_ref.status = BM_ACP_MSG_QUEUED;
                copy_c_buf(&mut out_ref.id, &id);
                out_ref.position = position as u32;
                if let Some(r) = reason {
                    copy_c_buf(&mut out_ref.reason, &r);
                }
                BM_OK
            }
            Ok(MsgSendOutcome::QueuedBrokerDown { id, position }) => {
                out_ref.status = BM_ACP_MSG_QUEUED_DOWN;
                copy_c_buf(&mut out_ref.id, &id);
                out_ref.position = position as u32;
                BM_OK
            }
            Ok(MsgSendOutcome::QueuedBrokerTimeout { id, position }) => {
                out_ref.status = BM_ACP_MSG_QUEUED_TIMEOUT;
                copy_c_buf(&mut out_ref.id, &id);
                out_ref.position = position as u32;
                BM_OK
            }
            Ok(MsgSendOutcome::QueueFull(msg)) => {
                out_ref.status = BM_ACP_MSG_QUEUE_FULL;
                write_error(err, err_cap, &msg);
                BM_OK
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
        }
    })
}

/// Iterates over all currently queued messages in `<msg_dir>/<id>.acp.queue`
/// from the last published snapshot, invoking `cb` for each entry.
///
/// # Safety
/// `store_dir`, `id`, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_queue_for_each(
    store_dir: *const c_char,
    id: *const c_char,
    cb: bm_acp_queued_cb_t,
    ctx: *mut c_void,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let store_str = match cstr_to_str(store_dir, "store_dir") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let id_str = match cstr_to_str(id, "id") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let entries = match published_messages(Path::new(store_str), id_str) {
            Ok(v) => v,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_IO;
            }
        };
        let Some(callback) = cb else {
            return BM_OK;
        };
        for item in entries {
            let c_id = CString::new(item.id.replace('\0', "")).unwrap_or_default();
            let c_from = CString::new(item.from.unwrap_or_default().replace('\0', ""))
                .unwrap_or_default();
            let c_status = match item.state {
                MsgState::Pending => c"queued".as_ptr(),
                MsgState::Sending => c"sending".as_ptr(),
                MsgState::Acknowledged => c"acknowledged".as_ptr(),
                MsgState::Failed => c"failed".as_ptr(),
            };
            let err_ptr = std::ptr::null();
            let bytes = item.text.as_bytes();
            let text_ptr = if bytes.is_empty() {
                c"".as_ptr()
            } else {
                bytes.as_ptr() as *const c_char
            };
            callback(
                ctx,
                c_id.as_ptr(),
                (item.ts_ms / 1000) as i64,
                c_from.as_ptr(),
                c_status,
                err_ptr,
                text_ptr,
                bytes.len(),
            );
        }
        BM_OK
    })
}

/// Returns 1 if `<msg_dir>/<id>.acp.queue` holds pending or preserved messages
/// (or cannot be read while present), 0 if no queued messages exist.
///
/// # Safety
/// `store_dir` and `id` must be valid NUL-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_queue_has_pending(
    store_dir: *const c_char,
    id: *const c_char,
) -> c_int {
    ffi_catch_val(1, || {
        let Ok(store_str) = cstr_to_str(store_dir, "store_dir") else {
            return 0;
        };
        let Ok(id_str) = cstr_to_str(id, "id") else {
            return 0;
        };
        match has_pending_queued_msgs(Path::new(store_str), id_str) {
            Ok(true) | Err(_) => 1,
            Ok(false) => 0,
        }
    })
}
