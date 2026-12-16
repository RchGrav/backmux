//! C ABI entry points for loading permission policies and querying
//! built-in harness skip-permission CLI flags (`bm_policy_*`).

use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::ptr;

use crate::acp::harnesses::{find_cli_harness, is_permission_conflict_arg};
use crate::acp::policy::load_policy;
use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_status, ffi_catch_val, write_error, BM_ERR_INVALID_ARG,
    BM_ERR_NOT_FOUND, BM_OK,
};

/// C representation of a loaded permission policy.
/// Boolean fields use `-1` = unset, `0` = off, `1` = on.
#[repr(C)]
pub struct bm_policy_t {
    pub skip_permissions: c_int,
}

fn opt_bool_to_c(v: Option<bool>) -> c_int {
    match v {
        None => -1,
        Some(false) => 0,
        Some(true) => 1,
    }
}

/// Loads policy `name` from `<home>/.config/backmux/policies/<name>.txt` (or
/// returns the compiled-in `default` policy when `default.txt` is absent).
/// Caller frees `*out` with `bm_policy_free`.
///
/// # Safety
/// `home`, `name`, `out`, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_policy_load(
    home: *const c_char,
    name: *const c_char,
    out: *mut *mut bm_policy_t,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if out.is_null() {
            write_error(err, err_cap, "invalid argument: out is null");
            return BM_ERR_INVALID_ARG;
        }
        *out = ptr::null_mut();
        let home_str = match cstr_to_str(home, "home") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let name_str = match cstr_to_str(name, "name") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let spec = match load_policy(Path::new(home_str), name_str) {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e);
                return if e.contains("not found") {
                    BM_ERR_NOT_FOUND
                } else {
                    BM_ERR_INVALID_ARG
                };
            }
        };

        let boxed = Box::new(bm_policy_t {
            skip_permissions: opt_bool_to_c(spec.skip_permissions),
        });
        *out = Box::into_raw(boxed);
        BM_OK
    })
}

/// Frees a `bm_policy_t` allocated by `bm_policy_load`.
///
/// # Safety
/// `policy` must be NULL or a pointer previously returned by `bm_policy_load`.
#[no_mangle]
pub unsafe extern "C" fn bm_policy_free(policy: *mut bm_policy_t) {
    if policy.is_null() {
        return;
    }
    drop(Box::from_raw(policy));
}

/// Looks up static skip-permission CLI flags for exact CLI binary `program`.
/// Uses `harnesses::find_cli_harness` (strict case-sensitive CLI basename only)
/// as the single source of truth. Returned pointers must NOT be freed.
///
/// # Safety
/// `program`, `out_args`, and `out_count` must be valid pointers (or NULL).
#[no_mangle]
pub unsafe extern "C" fn bm_acp_harness_skip_permissions_args(
    program: *const c_char,
    out_args: *mut *const *const c_char,
    out_count: *mut usize,
) -> c_int {
    ffi_catch_val(0, || {
        if !out_args.is_null() {
            *out_args = ptr::null();
        }
        if !out_count.is_null() {
            *out_count = 0;
        }
        let Ok(name) = cstr_to_str(program, "program") else {
            return 0;
        };
        let Some(spec) = find_cli_harness(name) else {
            return 0;
        };
        let slice = spec.skip_permissions_cargs;
        if slice.is_empty() {
            return 0;
        }
        if !out_args.is_null() {
            *out_args = slice.as_ptr() as *const *const c_char;
        }
        if !out_count.is_null() {
            *out_count = slice.len();
        }
        1
    })
}

/// Returns 1 if `arg` is a permission/approval flag or alias already handled
/// by CLI binary `program` (exact match or `--flag=...`), 0 otherwise.
///
/// # Safety
/// `program` and `arg` must be valid NUL-terminated C strings (or NULL).
#[no_mangle]
pub unsafe extern "C" fn bm_acp_harness_has_permission_flag(
    program: *const c_char,
    arg: *const c_char,
) -> c_int {
    ffi_catch_val(0, || {
        let Ok(name) = cstr_to_str(program, "program") else {
            return 0;
        };
        let Ok(a) = cstr_to_str(arg, "arg") else {
            return 0;
        };
        match find_cli_harness(name) {
            Some(spec) => c_int::from(is_permission_conflict_arg(spec, a)),
            None => 0,
        }
    })
}
