//! C ABI entry points for the MCP stdio server and server registry (`bm_mcp_*`).

use std::collections::BTreeMap;
use std::os::raw::{c_char, c_int};
use std::path::PathBuf;

use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_status, opt_cstr, status_of, write_error,
    BM_ERR_INVALID_ARG, BM_ERR_IO, BM_ERR_NOT_FOUND, BM_OK,
};
use crate::mcp::registry::{McpError, McpRegistry, McpServerEntry};
use crate::mcp::{McpServer, McpServerConfig};

/// C configuration struct for `bm_mcp_run_server`.
#[repr(C)]
pub struct bm_mcp_server_cfg_t {
    pub session_id: *const c_char,
    pub registry_path: *const c_char,
    pub vault_path: *const c_char,
    pub backmux_bin: *const c_char,
    /// Optional comma-separated list of server names for `--expose`.
    pub expose_csv: *const c_char,
    pub verbs_csv: *const c_char,
    pub control: c_int,
    pub sandbox_admin: c_int,
    pub store_dir: *const c_char,
}

fn mcp_status(err: &McpError) -> c_int {
    match err {
        McpError::InvalidArg(_) => BM_ERR_INVALID_ARG,
        McpError::NotFound(_) => BM_ERR_NOT_FOUND,
        McpError::Io(_) | McpError::Json(_) | McpError::Upstream(_) => BM_ERR_IO,
    }
}

/// Runs the Backmux MCP stdio server loop until stdin EOF.
///
/// # Safety
/// `cfg`, its non-null C string fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_run_server(
    cfg: *const bm_mcp_server_cfg_t,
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
            Ok(None) => "default".to_string(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let registry_path = match opt_cstr(cfg_ref.registry_path, "registry_path") {
            Ok(Some(s)) => PathBuf::from(s),
            Ok(None) => McpRegistry::default_path(),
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
            Ok(None) => "backmux".to_string(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let expose = match opt_cstr(cfg_ref.expose_csv, "expose_csv") {
            Ok(Some(csv)) => csv
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
            Ok(None) => Vec::new(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        let verbs = match opt_cstr(cfg_ref.verbs_csv, "verbs_csv") {
            Ok(names) => names
                .unwrap_or_default()
                .split(',')
                .map(str::to_owned)
                .collect(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let server_cfg = McpServerConfig {
            verbs,
            store_dir: match opt_cstr(cfg_ref.store_dir, "store_dir") {
                Ok(Some(dir)) => PathBuf::from(dir),
                _ => PathBuf::new(),
            },
            control: cfg_ref.control != 0,
            sandbox_admin: cfg_ref.sandbox_admin != 0,
            session_id,
            registry_path,
            vault_path,
            expose,
            backmux_bin,
            caller_sandbox: crate::mcp::bridge::CallerSandboxPolicy {
                launch_policy_name: (cfg_ref.sandbox_admin != 0
                    && std::env::var_os("BACKMUX_MCP_BOUND").is_some())
                .then(|| "system".to_string()),
                operator: std::env::var("BACKMUX_ROLE").as_deref() == Ok("operator"),
                ..Default::default()
            },
        };
        let mut server = match McpServer::open_with_stores(server_cfg, libc::geteuid() == 0) {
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

/// Return the saved JSON bytes for the CLI, including an invalid file for inspection.
///
/// # Safety
/// The caller supplies writable output pointers and releases the bytes with bm_bytes_free.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_registry_bytes(
    buf: *mut *mut u8, len: *mut usize, err: *mut c_char, err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if buf.is_null() || len.is_null() {
            return BM_ERR_INVALID_ARG;
        }
        match McpRegistry::raw(&McpRegistry::default_path()) {
            Ok(bytes) => {
                crate::ffi_util::write_owned_bytes(bytes.unwrap_or_default(), buf, len);
                BM_OK
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                mcp_status(&e)
            }
        }
    })
}

/// Adds or updates an MCP server entry in `registry_path` (or the default
/// `~/.config/backmux/mcp.json` when `registry_path` is NULL).
/// `secret_refs_csv` accepts comma-separated `ENV=SECRET_NAME` entries.
///
/// # Safety
/// All non-null string pointers and `args[..argc]` must be valid NUL-terminated C strings.
#[allow(clippy::too_many_arguments)]
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_registry_add(
    registry_path: *const c_char,
    name: *const c_char,
    command: *const c_char,
    args: *const *const c_char,
    argc: usize,
    secret_refs_csv: *const c_char,
    tags_csv: *const c_char,
    description: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let path = match opt_cstr(registry_path, "registry_path") {
            Ok(Some(s)) => PathBuf::from(s),
            Ok(None) => McpRegistry::default_path(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let name_str = match cstr_to_str(name, "name") {
            Ok(s) => s.to_string(),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let cmd_str = match cstr_to_str(command, "command") {
            Ok(s) => s.to_string(),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        if argc > 0 && args.is_null() {
            write_error(err, err_cap, "invalid argument: args is null");
            return BM_ERR_INVALID_ARG;
        }
        let mut arg_vec = Vec::with_capacity(argc);
        for i in 0..argc {
            match cstr_to_str(*args.add(i), "args[i]") {
                Ok(s) => arg_vec.push(s.to_string()),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }

        let mut secret_refs = BTreeMap::new();
        match opt_cstr(secret_refs_csv, "secret_refs_csv") {
            Ok(Some(csv)) => {
                for pair in csv.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let Some((k, v)) = pair.split_once('=') else {
                        write_error(err, err_cap, "secret_refs entries must use ENV=SECRET_NAME");
                        return BM_ERR_INVALID_ARG;
                    };
                    secret_refs.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
            Ok(None) => {}
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        }
        let tags = match opt_cstr(tags_csv, "tags_csv") {
            Ok(Some(csv)) => crate::api::upstreams::registry::parse_tags(&csv),
            Ok(None) => Vec::new(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let desc = match opt_cstr(description, "description") {
            Ok(Some(s)) => s,
            Ok(None) => String::new(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };

        match McpRegistry::register(&path, McpServerEntry {
            name: name_str,
            command: cmd_str,
            args: arg_vec,
            env: BTreeMap::new(),
            secret_refs,
            tags,
            description: desc,
        }) {
            Ok(_) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                mcp_status(&e)
            }
        }
    })
}

/// Removes an MCP server entry by `name` from `registry_path`.
///
/// # Safety
/// `registry_path` (if non-null), `name`, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_registry_remove(
    registry_path: *const c_char,
    name: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let path = match opt_cstr(registry_path, "registry_path") {
            Ok(Some(s)) => PathBuf::from(s),
            Ok(None) => McpRegistry::default_path(),
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let name_str = match cstr_to_str(name, "name") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        match McpRegistry::unregister(&path, name_str) {
            Ok(_) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                mcp_status(&e)
            }
        }
    })
}

/// Runs the stdio <-> Unix socket MCP bridge client (`backmux mcp --bridge <path>`).
///
/// # Safety
/// `sock_path` and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_run_bridge(
    sock_path: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let path_str = match cstr_to_str(sock_path, "sock_path") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        match crate::mcp::bridge::run_mcp_bridge_client(std::path::Path::new(path_str)) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                mcp_status(&e)
            }
        }
    })
}

/// Apply the broker's command restrictions after the direct server selects a public verb.
///
/// # Safety
/// The verb and each of the argc entries must be valid C strings.
/// The error buffer must accept err_cap bytes.
#[no_mangle]
pub unsafe extern "C" fn bm_mcp_check_direct(
    verb: *const c_char,
    args: *const *const c_char,
    argc: usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if argc > 0 && args.is_null() {
            return BM_ERR_INVALID_ARG;
        }
        let mut argv = Vec::new();
        for i in 0..=argc {
            let ptr = if i == 0 { verb } else { *args.add(i - 1) };
            match cstr_to_str(ptr, "command argument") {
                Ok(s) => argv.push(s.to_owned()),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }
        let config = crate::api::Config {
            verbs: vec![argv[0].clone()],
            control: true,
            ..Default::default()
        };
        if let Err(e) = config.check(&argv) {
            write_error(err, err_cap, &e.to_string());
            return BM_ERR_INVALID_ARG;
        }
        BM_OK
    })
}

#[no_mangle]
pub extern "C" fn bm_mcp_preference() -> *const c_char {
    use std::ffi::CString;
    use std::sync::OnceLock;
    static TEXT: OnceLock<CString> = OnceLock::new();
    TEXT.get_or_init(|| CString::new(crate::acp::system_prompt::TOOL_PREFERENCE).unwrap()).as_ptr()
}
