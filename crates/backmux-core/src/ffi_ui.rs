//! C ABI entry point for the Backmux interactive interface (`bm_interface_run`).

use std::os::raw::{c_char, c_int, c_void};

use crate::ffi_policy::{wrap_c_sandbox_spawner, BmAcpSandboxSpawnFn};
use crate::ffi_util::{
    clear_error, ffi_catch_status, opt_cstr, write_error, BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK,
};
use crate::ui::{self, InterfaceConfig, OutputFormat, UiError};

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
    /// Nonzero for `-c` / `--continue`.
    pub continue_recent: c_int,
    /// Nonzero for `-r` / `--resume` with no target (open picker).
    pub resume_picker: c_int,
    /// Optional target name or ID for `-r` / `--resume <target>`.
    pub resume_target: *const c_char,
    /// Optional session name for `-n` / `--name <name>`.
    pub session_name: *const c_char,
    /// Optional initial prompt query.
    pub initial_query: *const c_char,
    /// Optional initial model (`--model`).
    pub model: *const c_char,
    /// Optional initial permission mode (`--permission-mode`).
    pub permission_mode: *const c_char,
    /// Optional list of additional accessible directories (`--add-dir`).
    pub add_dirs: *const *const c_char,
    pub add_dir_count: usize,
    /// Nonzero for `-p` / `--print`.
    pub print_mode: c_int,
    /// Optional `"text"` or `"json"` for `--output-format`.
    pub output_format: *const c_char,
}

/// Runs the Backmux primary-screen interactive interface (or `-p` print mode) until exit.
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
        macro_rules! read_opt {
            ($ptr:expr, $name:expr) => {
                match opt_cstr($ptr, $name) {
                    Ok(v) => v,
                    Err((code, msg)) => {
                        write_error(err, err_cap, &msg);
                        return code;
                    }
                }
            };
        }
        let version = read_opt!(cfg_ref.version, "version").unwrap_or_default();
        let cwd = read_opt!(cfg_ref.cwd, "cwd").unwrap_or_else(|| {
            std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| ".".to_string())
        });
        let store_dir = read_opt!(cfg_ref.store_dir, "store_dir").map(std::path::PathBuf::from);
        let prefix_label = read_opt!(cfg_ref.prefix_label, "prefix_label")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Ctrl-Space".to_string());
        let resume_target = read_opt!(cfg_ref.resume_target, "resume_target");
        let session_name = read_opt!(cfg_ref.session_name, "session_name");
        let initial_query = read_opt!(cfg_ref.initial_query, "initial_query");
        let model = read_opt!(cfg_ref.model, "model");
        let permission_mode = read_opt!(cfg_ref.permission_mode, "permission_mode");
        let output_format = match read_opt!(cfg_ref.output_format, "output_format").as_deref() {
            None | Some("text") => OutputFormat::Text,
            Some("json") => OutputFormat::Json,
            Some(other) => {
                write_error(
                    err,
                    err_cap,
                    &format!("invalid --output-format '{other}' (expected text or json)"),
                );
                return BM_ERR_INVALID_ARG;
            }
        };

        let mut add_dirs = Vec::new();
        if cfg_ref.add_dir_count > 0 && !cfg_ref.add_dirs.is_null() {
            let slice = std::slice::from_raw_parts(cfg_ref.add_dirs, cfg_ref.add_dir_count);
            for &ptr in slice {
                if let Some(s) = read_opt!(ptr, "add_dir") {
                    if !s.is_empty() {
                        add_dirs.push(s);
                    }
                }
            }
        }

        let sandbox_spawn = cfg_ref
            .sandbox_spawn
            .map(|f| wrap_c_sandbox_spawner(f, cfg_ref.sandbox_ctx));

        let ui_cfg = InterfaceConfig {
            version,
            cwd,
            store_dir,
            skip_permissions: cfg_ref.skip_permissions != 0,
            prefix_label,
            sandbox_spawn,
            continue_recent: cfg_ref.continue_recent != 0,
            resume_picker: cfg_ref.resume_picker != 0,
            resume_target,
            session_name,
            initial_query,
            model,
            permission_mode,
            add_dirs,
            print_mode: cfg_ref.print_mode != 0,
            output_format,
        };
        match ui::run(ui_cfg) {
            Ok(()) => BM_OK,
            Err(UiError::NotATty) => {
                write_error(err, err_cap, "backmux interface requires a terminal");
                BM_ERR_INVALID_ARG
            }
            Err(UiError::Io(e)) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
            Err(UiError::Message(msg)) => {
                write_error(err, err_cap, &msg);
                BM_ERR_IO
            }
        }
    })
}
