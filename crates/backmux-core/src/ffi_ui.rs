//! C ABI entry point for the Backmux interactive interface (`bm_interface_run`).

use std::os::raw::{c_char, c_int, c_void};
use std::sync::{Arc, Mutex};

use crate::acp::server_sandbox::SandboxSpawnFn;
use crate::ffi_policy::{wrap_c_sandbox_spawner, BmAcpSandboxSpawnFn};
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
    /// Configured pane prefix key label (e.g. `"Ctrl-Space"`); may be null.
    pub prefix_label: *const c_char,
    /// Optional C sandbox child launcher callback for first-run ACP probes.
    pub sandbox_spawn: Option<BmAcpSandboxSpawnFn>,
    /// Opaque context pointer passed to `sandbox_spawn`.
    pub sandbox_ctx: *mut c_void,
}

fn serialize_sandbox_spawner(inner: SandboxSpawnFn) -> SandboxSpawnFn {
    let lock = Arc::new(Mutex::new(()));
    Arc::new(move |id, cwd, policy, bridge, argv, env| {
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        inner(id, cwd, policy, bridge, argv, env)
    })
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

        let prefix_label = match opt_cstr(cfg_ref.prefix_label, "prefix_label") {
            Ok(Some(s)) if !s.is_empty() => s,
            Ok(_) => "Ctrl-Space".to_string(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        let sandbox_spawn = cfg_ref
            .sandbox_spawn
            .map(|f| serialize_sandbox_spawner(wrap_c_sandbox_spawner(f, cfg_ref.sandbox_ctx)));

        let skip_permissions = cfg_ref.skip_permissions != 0;
        match ui::run(InterfaceConfig {
            version,
            cwd,
            store_dir,
            skip_permissions,
            prefix_label,
            sandbox_spawn,
        }) {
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
