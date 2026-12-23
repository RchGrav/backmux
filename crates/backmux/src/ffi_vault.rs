//! C ABI exports for the Backmux secrets vault (`bm_vault_*`).

use std::ffi::CString;
use std::os::raw::{c_char, c_int};
use std::ptr;

use zeroize::Zeroize;

use crate::ffi_util::{
    alloc_cstring, clear_error, cstr_to_str, ffi_catch_ptr, ffi_catch_status, ffi_catch_void,
    status_of, write_error, BM_ERR_INVALID_ARG, BM_OK,
};
use crate::vault::{Vault, VaultError};

/// Opaque C handle to an opened secrets vault.
#[repr(C)]
pub struct bm_vault_t {
    pub(crate) inner: Vault,
}

/// Check a label before displaying it in an interactive prompt.
///
/// # Safety
/// `name` must be a NUL-terminated string borrowed for this call. A non-null
/// `err` must point to `err_cap` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_validate_name(
    name: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        match cstr_to_str(name, "name").and_then(crate::vault::validate_secret_name) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                status_of(&e)
            }
        }
    })
}

/// # Safety
/// `path` must be a valid NUL-terminated C string; `err` (if non-null) must hold `err_cap` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_open(
    path: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> *mut bm_vault_t {
    ffi_catch_ptr(err, err_cap, || {
        clear_error(err, err_cap);
        let path_str = match cstr_to_str(path, "path") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return ptr::null_mut();
            }
        };
        match Vault::open(path_str) {
            Ok(inner) => Box::into_raw(Box::new(bm_vault_t { inner })),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                ptr::null_mut()
            }
        }
    })
}

/// # Safety
/// `vault` must be NULL or a handle returned by `bm_vault_open`, freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_close(vault: *mut bm_vault_t) {
    ffi_catch_void(|| {
        if !vault.is_null() {
            drop(Box::from_raw(vault));
        }
    });
}

/// # Safety
/// `vault`, `name`, `out_value`, and `err` (if non-null) must be valid pointers per `backmux_ffi.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_get(
    vault: *const bm_vault_t,
    name: *const c_char,
    out_value: *mut *mut c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_value.is_null() {
            *out_value = ptr::null_mut();
        }
        if vault.is_null() || out_value.is_null() {
            write_error(err, err_cap, "invalid argument: vault or out_value is null");
            return BM_ERR_INVALID_ARG;
        }
        let name_str = match cstr_to_str(name, "name") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        match (*vault).inner.get(name_str) {
            Some(val) => match alloc_cstring(val) {
                Ok(ptr) => {
                    *out_value = ptr;
                    BM_OK
                }
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    status_of(&e)
                }
            },
            None => {
                let e = VaultError::NotFound(name_str.to_string());
                write_error(err, err_cap, &e.to_string());
                status_of(&e)
            }
        }
    })
}

/// # Safety
/// The vault and name are borrowed for this call. Free the returned text with bm_secret_free.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_confirmation(
    vault: *const bm_vault_t,
    name: *const c_char,
) -> *mut c_char {
    ffi_catch_ptr(ptr::null_mut(), 0, || {
        let Some(v) = vault.as_ref() else { return ptr::null_mut() };
        let Ok(name) = cstr_to_str(name, "name") else { return ptr::null_mut() };
        let Some(value) = v.inner.get(name) else { return ptr::null_mut() };
        let (length, masked) = crate::vault::preview(value);
        let unit = if length == 1 { "character" } else { "characters" };
        alloc_cstring(&format!("Saved {length} {unit} · {masked}")).unwrap_or(ptr::null_mut())
    })
}

/// # Safety
/// The vault and name are borrowed for this call. Free the returned text with bm_secret_free.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_list_preview(
    vault: *const bm_vault_t,
    name: *const c_char,
) -> *mut c_char {
    ffi_catch_ptr(ptr::null_mut(), 0, || {
        let Some(v) = vault.as_ref() else { return ptr::null_mut() };
        let Ok(name) = cstr_to_str(name, "name") else { return ptr::null_mut() };
        let Some(value) = v.inner.get(name) else { return ptr::null_mut() };
        alloc_cstring(&crate::vault::list_preview(value)).unwrap_or(ptr::null_mut())
    })
}

/// # Safety
/// `vault`, `name`, `value`, and `err` (if non-null) must be valid pointers per `backmux_ffi.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_set(
    vault: *mut bm_vault_t,
    name: *const c_char,
    value: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    write_vault(vault, name, value, None, err, err_cap)
}

/// # Safety
/// All arguments are borrowed for this call as specified by backmux_ffi.h.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_write(
    vault: *mut bm_vault_t,
    name: *const c_char,
    value: *const c_char,
    replace: bool,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    write_vault(vault, name, value, Some(replace), err, err_cap)
}

unsafe fn write_vault(
    vault: *mut bm_vault_t,
    name: *const c_char,
    value: *const c_char,
    replace: Option<bool>,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if vault.is_null() {
            write_error(err, err_cap, "invalid argument: vault is null");
            return BM_ERR_INVALID_ARG;
        }
        let name_str = match cstr_to_str(name, "name") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let val_str = match cstr_to_str(value, "value") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        match (*vault).inner.write_secret(name_str, val_str, replace) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                status_of(&e)
            }
        }
    })
}

/// # Safety
/// `vault`, `name`, and `err` (if non-null) must be valid pointers per `backmux_ffi.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_remove(
    vault: *mut bm_vault_t,
    name: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if vault.is_null() {
            write_error(err, err_cap, "invalid argument: vault is null");
            return BM_ERR_INVALID_ARG;
        }
        let name_str = match cstr_to_str(name, "name") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        match (*vault).inner.remove(name_str) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                status_of(&e)
            }
        }
    })
}

/// # Safety
/// `vault`, `out_names`, `out_count`, and `err` (if non-null) must be valid pointers per `backmux_ffi.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_list(
    vault: *const bm_vault_t,
    out_names: *mut *mut *mut c_char,
    out_count: *mut usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !out_names.is_null() {
            *out_names = ptr::null_mut();
        }
        if !out_count.is_null() {
            *out_count = 0;
        }
        if vault.is_null() || out_names.is_null() || out_count.is_null() {
            write_error(err, err_cap, "invalid argument: null pointer");
            return BM_ERR_INVALID_ARG;
        }

        let names = (*vault).inner.list();
        if names.is_empty() {
            return BM_OK;
        }

        let mut c_names: Vec<*mut c_char> = Vec::with_capacity(names.len());
        for name in names {
            match alloc_cstring(name) {
                Ok(p) => c_names.push(p),
                Err(e) => {
                    for p in c_names {
                        drop(CString::from_raw(p));
                    }
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }

        let mut boxed = c_names.into_boxed_slice();
        *out_count = boxed.len();
        *out_names = boxed.as_mut_ptr();
        std::mem::forget(boxed);
        BM_OK
    })
}

/// # Safety
/// `names` and `count` must match a prior `bm_vault_list` call and be freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_list_free(names: *mut *mut c_char, count: usize) {
    ffi_catch_void(|| {
        if names.is_null() || count == 0 {
            return;
        }
        let slice_vec = Vec::from_raw_parts(names, count, count);
        for p in slice_vec {
            if !p.is_null() {
                drop(CString::from_raw(p));
            }
        }
    });
}

/// # Safety
/// `secret` must be NULL or a string returned by `bm_vault_get`, `bm_vault_confirmation` or `bm_vault_list_preview`, freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_secret_free(secret: *mut c_char) {
    ffi_catch_void(|| {
        if secret.is_null() {
            return;
        }
        let mut bytes = CString::from_raw(secret).into_bytes_with_nul();
        bytes.zeroize();
    });
}

/// # Safety
/// `buf` and `len` must match a prior masker allocation and be freed at most once.
#[no_mangle]
pub unsafe extern "C" fn bm_bytes_free(buf: *mut u8, len: usize) {
    ffi_catch_void(|| {
        if !buf.is_null() && len > 0 {
            drop(Vec::from_raw_parts(buf, len, len));
        }
    });
}

/// Uncovers one masked `.env` file entry (`bmv1:<vault_name>:<masked_5char_tail>`)
/// only for a verified Backmux-launched child/descendant matching `registry_id`.
///
/// # Safety
/// All non-null string pointers must be NUL-terminated. `out_key` and `out_value`
/// are allocated and must be freed via `bm_secret_free`.
#[no_mangle]
pub unsafe extern "C" fn bm_vault_uncover_dotenv_line(
    vault: *const bm_vault_t,
    line: *const c_char,
    registry_id: *const c_char,
    program: *const c_char,
    child_pid: u32,
    launcher_pid: u32,
    out_key: *mut *mut c_char,
    out_name: *mut *mut c_char,
    out_value: *mut *mut c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if vault.is_null() || out_key.is_null() || out_name.is_null() || out_value.is_null() {
            write_error(err, err_cap, "invalid argument: null pointer");
            return BM_ERR_INVALID_ARG;
        }
        *out_key = ptr::null_mut();
        *out_name = ptr::null_mut();
        *out_value = ptr::null_mut();
        let (line_s, rid_s, prog_s) = match (
            cstr_to_str(line, "line"),
            cstr_to_str(registry_id, "registry_id"),
            cstr_to_str(program, "program"),
        ) {
            (Ok(a), Ok(b), Ok(c)) => (a, b, c),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let entries = crate::vault::dotenv::parse_masked_dotenv(line_s);
        if entries.is_empty() {
            write_error(err, err_cap, "not a bmv1 masked dotenv entry");
            return BM_ERR_INVALID_ARG;
        }
        let home = crate::util::sys::resolve_home_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let manifest = crate::agent_registry::load_manifest_cached_only(&home);
        match crate::vault::dotenv::uncover_for_verified_launch(
            &entries,
            &(*vault).inner,
            rid_s,
            prog_s,
            child_pid,
            launcher_pid,
            &manifest,
        ) {
            Ok((mut env_pairs, mut mask_pairs)) => {
                use zeroize::Zeroize;
                let kp = alloc_cstring(&env_pairs[0].0);
                let np = alloc_cstring(&mask_pairs[0].0);
                let vp = alloc_cstring(&env_pairs[0].1);
                env_pairs[0].1.zeroize();
                mask_pairs[0].1.zeroize();
                match (kp, np, vp) {
                    (Ok(kp), Ok(np), Ok(vp)) => {
                        *out_key = kp;
                        *out_name = np;
                        *out_value = vp;
                        BM_OK
                    }
                    (k_res, n_res, v_res) => {
                        if let Ok(p) = k_res {
                            bm_secret_free(p);
                        }
                        if let Ok(p) = n_res {
                            bm_secret_free(p);
                        }
                        if let Ok(p) = v_res {
                            bm_secret_free(p);
                        }
                        write_error(err, err_cap, "allocation failed");
                        BM_ERR_INVALID_ARG
                    }
                }
            }
            Err(msg) => {
                write_error(err, err_cap, &msg);
                BM_ERR_INVALID_ARG
            }
        }
    })
}
