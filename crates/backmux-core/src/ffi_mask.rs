//! C ABI exports for the slice and streaming secret masker (`bm_masker_*`,
//! `bm_mask_stream_*`).

use std::os::raw::{c_char, c_int};
use std::ptr;
use std::slice;
use std::sync::Arc;

use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_ptr, ffi_catch_status, ffi_catch_void, write_error,
    write_owned_bytes, BM_ERR_INVALID_ARG, BM_OK,
};
use crate::ffi_vault::bm_vault_t;
use crate::vault::mask::{MaskStream, SecretMasker};

/// Opaque C handle to an immutable compiled secret masker.
#[repr(C)]
pub struct bm_masker_t {
    inner: Arc<SecretMasker>,
}

impl bm_masker_t {
    /// Borrow this handle from the caller's stack for one synchronous
    /// render. The application keeps the compiled patterns unchanged.
    pub fn shared(masker: &Arc<SecretMasker>) -> Option<Self> {
        (!masker.is_empty()).then(|| Self {
            inner: Arc::clone(masker),
        })
    }
}

/// Opaque C handle to a streaming secret masker.
#[repr(C)]
pub struct bm_mask_stream_t {
    inner: MaskStream,
}

/// # Safety
/// `vault` and `err` (if non-null) must be valid pointers per `backmux_core.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_masker_new(
    vault: *const bm_vault_t,
    err: *mut c_char,
    err_cap: usize,
) -> *mut bm_masker_t {
    ffi_catch_ptr(err, err_cap, || {
        clear_error(err, err_cap);
        if vault.is_null() {
            write_error(err, err_cap, "invalid argument: vault is null");
            return ptr::null_mut();
        }
        match (*vault).inner.masker() {
            Ok(m) => Box::into_raw(Box::new(bm_masker_t { inner: Arc::new(m) })),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                ptr::null_mut()
            }
        }
    })
}

/// # Safety
/// `names` and `values` must each point to `count` valid C strings; `err` (if non-null) holds `err_cap` bytes.
#[no_mangle]
pub unsafe extern "C" fn bm_masker_new_from_pairs(
    names: *const *const c_char,
    values: *const *const c_char,
    count: usize,
    err: *mut c_char,
    err_cap: usize,
) -> *mut bm_masker_t {
    ffi_catch_ptr(err, err_cap, || {
        clear_error(err, err_cap);
        if count > 0 && (names.is_null() || values.is_null()) {
            write_error(err, err_cap, "invalid argument: names or values is null");
            return ptr::null_mut();
        }

        let mut pairs = Vec::with_capacity(count);
        for i in 0..count {
            let name = match cstr_to_str(*names.add(i), "names[i]") {
                Ok(s) => s,
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return ptr::null_mut();
                }
            };
            let value = match cstr_to_str(*values.add(i), "values[i]") {
                Ok(s) => s,
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return ptr::null_mut();
                }
            };
            pairs.push((name, value));
        }

        match SecretMasker::from_pairs(pairs) {
            Ok(m) => Box::into_raw(Box::new(bm_masker_t { inner: Arc::new(m) })),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                ptr::null_mut()
            }
        }
    })
}

/// # Safety
/// `masker` must be NULL or a handle returned by `bm_masker_new*`, freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_masker_free(masker: *mut bm_masker_t) {
    ffi_catch_void(|| {
        if !masker.is_null() {
            drop(Box::from_raw(masker));
        }
    });
}

/// # Safety
/// `masker`, `input` (when `input_len > 0`), `out_buf`, `out_len`, and `err` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_masker_apply(
    masker: *const bm_masker_t,
    input: *const u8,
    input_len: usize,
    out_buf: *mut *mut u8,
    out_len: *mut usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_buf.is_null() {
            *out_buf = ptr::null_mut();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        if masker.is_null() || out_buf.is_null() || out_len.is_null() {
            write_error(err, err_cap, "invalid argument: null pointer");
            return BM_ERR_INVALID_ARG;
        }
        if input_len > 0 && input.is_null() {
            write_error(err, err_cap, "invalid argument: input is null");
            return BM_ERR_INVALID_ARG;
        }
        let slice = if input_len == 0 {
            &[]
        } else {
            slice::from_raw_parts(input, input_len)
        };
        let masked = (*masker).inner.mask_bytes(slice);
        write_owned_bytes(masked, out_buf, out_len);
        BM_OK
    })
}

/// # Safety
/// `masker`, `input` (when `input_len > 0`), `out_ranges`, `out_pair_count`, and `err` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_masker_match_ranges(
    masker: *const bm_masker_t,
    input: *const u8,
    input_len: usize,
    out_ranges: *mut *mut usize,
    out_pair_count: *mut usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_ranges.is_null() {
            *out_ranges = ptr::null_mut();
        }
        if !out_pair_count.is_null() {
            *out_pair_count = 0;
        }
        if masker.is_null() || out_ranges.is_null() || out_pair_count.is_null() {
            write_error(err, err_cap, "invalid argument: null pointer");
            return BM_ERR_INVALID_ARG;
        }
        if input_len > 0 && input.is_null() {
            write_error(err, err_cap, "invalid argument: input is null");
            return BM_ERR_INVALID_ARG;
        }
        let slice = if input_len == 0 {
            &[]
        } else {
            slice::from_raw_parts(input, input_len)
        };
        let ranges = (*masker).inner.match_ranges(slice);
        if ranges.is_empty() {
            return BM_OK;
        }
        let pair_count = ranges.len();
        let mut flat = Vec::with_capacity(pair_count * 2);
        for (start, end) in ranges {
            flat.push(start);
            flat.push(end);
        }
        let mut boxed = flat.into_boxed_slice();
        *out_ranges = boxed.as_mut_ptr();
        *out_pair_count = pair_count;
        std::mem::forget(boxed);
        BM_OK
    })
}

/// # Safety
/// `ranges` and `pair_count` must match a prior `bm_masker_match_ranges` call and be freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_ranges_free(ranges: *mut usize, pair_count: usize) {
    ffi_catch_void(|| {
        if !ranges.is_null() && pair_count > 0 {
            drop(Vec::from_raw_parts(ranges, pair_count * 2, pair_count * 2));
        }
    });
}

/// # Safety
/// `masker` and `err` (if non-null) must be valid pointers per `backmux_core.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_mask_stream_new(
    masker: *const bm_masker_t,
    err: *mut c_char,
    err_cap: usize,
) -> *mut bm_mask_stream_t {
    ffi_catch_ptr(err, err_cap, || {
        clear_error(err, err_cap);
        if masker.is_null() {
            write_error(err, err_cap, "invalid argument: masker is null");
            return ptr::null_mut();
        }
        let stream = MaskStream::new(Arc::clone(&(*masker).inner));
        Box::into_raw(Box::new(bm_mask_stream_t { inner: stream }))
    })
}

/// # Safety
/// `stream`, `chunk` (when `chunk_len > 0`), `out_buf`, `out_len`, and `err` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mask_stream_push(
    stream: *mut bm_mask_stream_t,
    chunk: *const u8,
    chunk_len: usize,
    out_buf: *mut *mut u8,
    out_len: *mut usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_buf.is_null() {
            *out_buf = ptr::null_mut();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        if stream.is_null() || out_buf.is_null() || out_len.is_null() {
            write_error(err, err_cap, "invalid argument: null pointer");
            return BM_ERR_INVALID_ARG;
        }
        if chunk_len > 0 && chunk.is_null() {
            write_error(err, err_cap, "invalid argument: chunk is null");
            return BM_ERR_INVALID_ARG;
        }
        let slice = if chunk_len == 0 {
            &[]
        } else {
            slice::from_raw_parts(chunk, chunk_len)
        };
        let out = (*stream).inner.push(slice);
        write_owned_bytes(out, out_buf, out_len);
        BM_OK
    })
}

/// # Safety
/// `stream`, `out_buf`, `out_len`, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mask_stream_finish(
    stream: *mut bm_mask_stream_t,
    out_buf: *mut *mut u8,
    out_len: *mut usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_buf.is_null() {
            *out_buf = ptr::null_mut();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        if stream.is_null() || out_buf.is_null() || out_len.is_null() {
            write_error(err, err_cap, "invalid argument: null pointer");
            return BM_ERR_INVALID_ARG;
        }
        let out = (*stream).inner.finish();
        write_owned_bytes(out, out_buf, out_len);
        BM_OK
    })
}

/// # Safety
/// `stream`, `out_ptr`, and `out_len` must be valid pointers. The returned pointer
/// borrows `stream`'s pending buffer and is valid until the next mutating call on `stream`.
#[no_mangle]
pub unsafe extern "C" fn bm_mask_stream_pending(
    stream: *const bm_mask_stream_t,
    out_ptr: *mut *const u8,
    out_len: *mut usize,
) {
    ffi_catch_void(|| {
        if !out_ptr.is_null() {
            *out_ptr = ptr::null();
        }
        if !out_len.is_null() {
            *out_len = 0;
        }
        if stream.is_null() || out_ptr.is_null() || out_len.is_null() {
            return;
        }
        let pending = (*stream).inner.pending();
        if !pending.is_empty() {
            *out_ptr = pending.as_ptr();
            *out_len = pending.len();
        }
    });
}

/// # Safety
/// `stream` must be NULL or a handle returned by `bm_mask_stream_new`, freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_mask_stream_free(stream: *mut bm_mask_stream_t) {
    ffi_catch_void(|| {
        if !stream.is_null() {
            drop(Box::from_raw(stream));
        }
    });
}
