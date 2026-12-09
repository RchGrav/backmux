//! C ABI entry points for the ACP stdio broker and harness registry (`bm_acp_*`).

use std::os::raw::{c_char, c_int};

use crate::acp::broker::{run_stdio_broker, AcpBrokerConfig};
use crate::acp::harnesses::find_harness;
use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_status, ffi_catch_val, opt_cstr, status_of, write_error,
    BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK,
};
use crate::vault::Vault;

/// C configuration struct for `bm_acp_run_broker`.
#[repr(C)]
pub struct bm_acp_broker_cfg_t {
    pub backmux_bin: *const c_char,
    pub backmux_session_id: *const c_char,
    pub host: *const c_char,
    pub cwd: *const c_char,
    pub harness: *const c_char,
    pub vault_path: *const c_char,
    pub command: *const *const c_char,
    pub command_argc: usize,
}

/// Returns 1 if `name` matches a built-in ACP harness, 0 otherwise.
///
/// # Safety
/// `name` must be NULL or a valid NUL-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_has_harness(name: *const c_char) -> c_int {
    ffi_catch_val(0, || {
        let Ok(s) = cstr_to_str(name, "name") else {
            return 0;
        };
        c_int::from(find_harness(s).is_some())
    })
}

/// Runs the ACP stdio broker using the supplied configuration.
///
/// # Safety
/// `cfg`, its non-null string/argv fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_run_broker(
    cfg: *const bm_acp_broker_cfg_t,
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

        let backmux_bin = match opt_cstr(cfg_ref.backmux_bin, "backmux_bin") {
            Ok(Some(s)) => s,
            Ok(None) => "backmux".to_string(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let backmux_session_id = match opt_cstr(cfg_ref.backmux_session_id, "backmux_session_id") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let host = match opt_cstr(cfg_ref.host, "host") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let cwd = match opt_cstr(cfg_ref.cwd, "cwd") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let harness = match opt_cstr(cfg_ref.harness, "harness") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let vault_path = match opt_cstr(cfg_ref.vault_path, "vault_path") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        if cfg_ref.command_argc > 0 && cfg_ref.command.is_null() {
            write_error(err, err_cap, "invalid argument: command is null");
            return BM_ERR_INVALID_ARG;
        }
        let mut command = Vec::with_capacity(cfg_ref.command_argc);
        for i in 0..cfg_ref.command_argc {
            match cstr_to_str(*cfg_ref.command.add(i), "command[i]") {
                Ok(s) => command.push(s.to_string()),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }

        let vault = match vault_path {
            Some(path) => match Vault::open(path) {
                Ok(v) => Some(v),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            },
            None => None,
        };

        let broker_cfg = AcpBrokerConfig {
            backmux_bin,
            backmux_session_id,
            host,
            cwd,
            harness,
            command,
        };

        match run_stdio_broker(&broker_cfg, vault.as_ref()) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
        }
    })
}
