//! C ABI entry point for the Backmux interactive interface (`bm_interface_run`).

use std::os::raw::{c_char, c_int};

use crate::ffi_util::{
    clear_error, ffi_catch_status, opt_cstr, write_error, BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK,
};
use crate::ui::{self, InterfaceConfig, UiError};

/// C configuration struct for `bm_interface_run`.
#[repr(C)]
pub struct bm_interface_cfg_t {
    pub version: *const c_char,
    pub cwd: *const c_char,
    /// The user's store directory, where ACP broker sockets are; may be null.
    pub store_dir: *const c_char,
    /// Nonzero for `--dangerously-skip-permissions`.
    pub skip_permissions: c_int,
}

/// Runs the Backmux primary-screen interactive interface until exit.
///
/// # Safety
/// `cfg`, its non-null C string fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_interface_run(
    cfg: *const bm_interface_cfg_t,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if cfg.is_null() {
            write_error(err, err_cap, "invalid argument: cfg is null");
            return BM_ERR_INVALID_ARG;
        }
        let cfg_ref = &*cfg;
        let version = match opt_cstr(cfg_ref.version, "version") {
            Ok(Some(s)) => s,
            Ok(None) => String::new(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let cwd = match opt_cstr(cfg_ref.cwd, "cwd") {
            Ok(Some(s)) => s,
            Ok(None) => std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| ".".to_string()),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        let store_dir = match opt_cstr(cfg_ref.store_dir, "store_dir") {
            Ok(dir) => dir.map(std::path::PathBuf::from),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        let skip_permissions = cfg_ref.skip_permissions != 0;
        match ui::run(InterfaceConfig { version, cwd, store_dir, skip_permissions }) {
            Ok(()) => BM_OK,
            Err(UiError::NotATty) => {
                write_error(err, err_cap, "backmux interface requires a terminal");
                BM_ERR_INVALID_ARG
            }
            Err(UiError::Io(e)) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
        }
    })
}
