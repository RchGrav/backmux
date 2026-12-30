//! Application ABI adapters for scoped Todo MCP and the managed tunnel.
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;
use crate::ffi_util::{clear_error, cstr_to_str, ffi_catch_status, opt_cstr, status_of,
    write_error, BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK};
use crate::ffi_mcp::mcp_status;

/// C configuration struct for `bm_mcp_run_todo_server` (`backmux mcp --todo`).
#[repr(C)]
pub struct bm_mcp_todo_cfg_t {
    pub session_id: *const c_char,
    pub vault_path: *const c_char,
    pub backmux_bin: *const c_char,
    pub store_dir: *const c_char,
    pub project: *const c_char,
    pub role: *const c_char,
    pub client_name: *const c_char,
}

/// Runs the dedicated Backmux Todo MCP stdio server (`backmux mcp --todo`).
///
/// # Safety
/// `cfg`, its non-null C string fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_run_todo_server(
    cfg: *const bm_mcp_todo_cfg_t,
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
        let session_id = match opt_cstr(cfg_ref.session_id, "session_id") {
            Ok(Some(s)) => s,
            Ok(None) => std::env::var("BACKMUX_ID").unwrap_or_else(|_| "todo-stdio".into()),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let vault_path = match opt_cstr(cfg_ref.vault_path, "vault_path") {
            Ok(v) => v.map(PathBuf::from),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let backmux_bin = match opt_cstr(cfg_ref.backmux_bin, "backmux_bin") {
            Ok(Some(s)) => s,
            Ok(None) => crate::util::sys::resolve_backmux_bin(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let store_dir = match opt_cstr(cfg_ref.store_dir, "store_dir") {
            Ok(Some(s)) => PathBuf::from(s),
            Ok(None) => PathBuf::new(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let role_raw = match opt_cstr(cfg_ref.role, "role") {
            Ok(Some(s)) => s,
            Ok(None) => std::env::var("BACKMUX_TODO_MCP_ROLE").unwrap_or_default(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let role = match crate::mcp::todo_server::TodoMcpRole::parse(&role_raw) {
            Ok(r) => r,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                return BM_ERR_INVALID_ARG;
            }
        };
        let client_name = match opt_cstr(cfg_ref.client_name, "client_name") {
            Ok(Some(s)) if !s.trim().is_empty() => s,
            Ok(_) => "mcp-todo".into(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let project_root = match opt_cstr(cfg_ref.project, "project") {
            Ok(Some(sel)) if !sel.trim().is_empty() => {
                let candidate = PathBuf::from(sel.trim());
                if candidate.is_dir() {
                    candidate.canonicalize().unwrap_or(candidate)
                } else {
                    match crate::api::projects::resolve_registered_project_strict(
                        &store_dir,
                        Some(&cwd),
                        sel.trim(),
                    ) {
                        Ok(entry) => entry.root,
                        Err(msg) => {
                            write_error(err, err_cap, &msg);
                            return BM_ERR_INVALID_ARG;
                        }
                    }
                }
            }
            Ok(_) => cwd,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        let mut todo_cfg =
            crate::mcp::todo_server::TodoMcpConfig::new(store_dir, project_root, role);
        todo_cfg.session_id = session_id;
        todo_cfg.vault_path = vault_path;
        todo_cfg.backmux_bin = backmux_bin;
        todo_cfg.client_name = client_name;
        todo_cfg.lock_client_name = !cfg_ref.client_name.is_null();

        let mut server = match crate::mcp::todo_server::TodoMcpServer::open(todo_cfg) {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return mcp_status(&e);
            }
        };
        match server.run_stdio() {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                mcp_status(&e)
            }
        }
    })
}

/// Runs `backmux mcp tunnel ...` subcommands.
///
/// # Safety
/// `store_dir`, `args[..argc]`, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_tunnel_command(
    store_dir: *const c_char,
    args: *const *const c_char,
    argc: usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let store = match opt_cstr(store_dir, "store_dir") {
            Ok(Some(s)) if !s.is_empty() => PathBuf::from(s),
            _ => {
                write_error(err, err_cap, "cannot resolve Backmux store directory");
                return BM_ERR_IO;
            }
        };
        if argc > 0 && args.is_null() {
            write_error(err, err_cap, "invalid argument: args is null");
            return BM_ERR_INVALID_ARG;
        }
        let mut vec_args = Vec::with_capacity(argc);
        for i in 0..argc {
            match cstr_to_str(*args.add(i), "args[i]") {
                Ok(s) => vec_args.push(s.to_string()),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        match crate::mcp::tunnel::run_tunnel_cli(&store, &cwd, &vec_args) {
            Ok(_) => BM_OK,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                BM_ERR_IO
            }
        }
    })
}
