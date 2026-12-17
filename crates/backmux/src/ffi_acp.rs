//! C ABI entry points for the ACP stdio broker and harness registry (`bm_acp_*`).

use std::os::raw::{c_char, c_int};
use std::path::PathBuf;

use crate::acp::broker::{run_stdio_broker, AcpBrokerConfig};
use crate::acp::deploy::{remote_install, DeployState};
use crate::acp::harnesses::find_harness;
use crate::acp::policy::{load_policy, BrokerPolicy};
use crate::acp::server::AcpServerConfig;
use crate::acp::server_spawn::run_with_credentials;
use crate::acp::sock::{broker_socket_path, run_stdio_to_socket};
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
    pub role: *const c_char,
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

/// Validates `--agent` synchronously before spawning a durable broker.
///
/// # Safety
/// `agent`, optional `host`, and optional `err` (`err_cap` bytes) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_validate_agent(
    agent: *const c_char,
    host: *const c_char,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let Ok(agent_name) = cstr_to_str(agent, "agent") else {
            write_error(err, err_cap, "--agent requires a non-empty agent name");
            return BM_ERR_INVALID_ARG;
        };
        if agent_name.is_empty() {
            write_error(err, err_cap, "--agent requires a non-empty agent name");
            return BM_ERR_INVALID_ARG;
        }
        let host_opt = match opt_cstr(host, "host") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        if host_opt.as_deref().is_some_and(|h| !h.is_empty()) {
            if find_harness(agent_name).is_none() {
                write_error(
                    err,
                    err_cap,
                    &format!("unknown remote ACP harness '{agent_name}' (supported: claude, codex, agy, opencode, gemini)"),
                );
                return BM_ERR_INVALID_ARG;
            }
            return BM_OK;
        }
        let home = match crate::acp::registry::resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                write_error(err, err_cap, &e);
                return BM_ERR_INVALID_ARG;
            }
        };
        let path_var = std::env::var("PATH").unwrap_or_default();
        match crate::acp::registry_detect::validate_local_agent_launch(agent_name, &path_var, &home) {
            Ok(()) => BM_OK,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                BM_ERR_INVALID_ARG
            }
        }
    })
}

/// Runs the ACP stdio broker using the supplied configuration.
///
/// # Safety
/// `cfg`, its non-null string/argv fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_run_broker(
    cfg: *const bm_acp_broker_cfg_t,
    exit_code_out: *mut c_int,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !exit_code_out.is_null() {
            *exit_code_out = 0;
        }
        if cfg.is_null() {
            write_error(err, err_cap, "invalid argument: cfg is null");
            return BM_ERR_INVALID_ARG;
        }
        let cfg_ref = &*cfg;

        let backmux_bin = match opt_cstr(cfg_ref.backmux_bin, "backmux_bin") {
            Ok(v) => v,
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
        let role = match opt_cstr(cfg_ref.role, "role") {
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
            role,
            command,
        };

        match run_stdio_broker(&broker_cfg, vault.as_ref()) {
            Ok(code) => {
                if !exit_code_out.is_null() {
                    *exit_code_out = code as c_int;
                }
                BM_OK
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
        }
    })
}

/// C configuration struct for `bm_acp_serve`.
#[repr(C)]
pub struct bm_acp_serve_cfg_t {
    pub id: *const c_char,
    pub store_dir: *const c_char,
    pub backmux_bin: *const c_char,
    pub host: *const c_char,
    pub cwd: *const c_char,
    pub harness: *const c_char,
    pub role: *const c_char,
    pub vault_path: *const c_char,
    pub policy: *const c_char,
    pub command: *const *const c_char,
    pub command_argc: usize,
    pub refs: *const *const c_char,
    pub ref_count: usize,
    pub system_prompt: *const c_char,
}

/// Runs the durable headless ACP broker server on
/// `<store_dir>/console/<id>.acp.sock` with event log `<store_dir>/logs/<id>.acp`.
///
/// # Safety
/// `cfg`, its non-null string/argv fields, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_serve(
    cfg: *const bm_acp_serve_cfg_t,
    exit_code_out: *mut c_int,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if !exit_code_out.is_null() {
            *exit_code_out = 0;
        }
        if cfg.is_null() {
            write_error(err, err_cap, "invalid argument: cfg is null");
            return BM_ERR_INVALID_ARG;
        }
        let cfg_ref = &*cfg;

        let id = match cstr_to_str(cfg_ref.id, "id") {
            Ok(s) => s.to_string(),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let store_dir = match cstr_to_str(cfg_ref.store_dir, "store_dir") {
            Ok(s) => PathBuf::from(s),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let backmux_bin = match opt_cstr(cfg_ref.backmux_bin, "backmux_bin") {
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
        let role = match opt_cstr(cfg_ref.role, "role") {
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
        let policy_name = match opt_cstr(cfg_ref.policy, "policy") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        let policy = match policy_name.as_deref() {
            Some(name) => {
                let home = match crate::acp::registry::resolve_home_dir() {
                    Ok(h) => h,
                    Err(e) => {
                        write_error(err, err_cap, &e);
                        return BM_ERR_INVALID_ARG;
                    }
                };
                match load_policy(&home, name) {
                    Ok(spec) => BrokerPolicy::Named(spec),
                    Err(e) => {
                        write_error(err, err_cap, &e);
                        return BM_ERR_INVALID_ARG;
                    }
                }
            }
            None => BrokerPolicy::Ask,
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

        let server_cfg = AcpServerConfig {
            id,
            store_dir,
            backmux_bin,
            host,
            cwd,
            harness,
            role,
            command,
            policy,
        };

        let mut refs = Vec::new();
        if cfg_ref.ref_count > 0 && cfg_ref.refs.is_null() {
            write_error(err, err_cap, "Missing credential references.");
            return BM_ERR_INVALID_ARG;
        }
        for i in 0..cfg_ref.ref_count {
            match cstr_to_str(*cfg_ref.refs.add(i), "credential reference") {
                Ok(s) => refs.push(s),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }
        let system_prompt = match opt_cstr(cfg_ref.system_prompt, "system_prompt") {
            Ok(v) => v,
            Err((code, msg)) => {
                write_error(err, err_cap, &msg);
                return code;
            }
        };
        match run_with_credentials(&server_cfg, vault.as_ref(), &refs, system_prompt) {
            Ok(code) => {
                if !exit_code_out.is_null() {
                    // -1 signals unknown exit status instead of fabricating 0 or 1.
                    *exit_code_out = code.unwrap_or(-1) as c_int;
                }
                BM_OK
            }
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
        }
    })
}

/// Connects stdin/stdout to an existing ACP broker Unix-domain socket at
/// `<store_dir>/console/<id>.acp.sock`.
///
/// # Safety
/// `store_dir`, `id`, and `err` (if non-null) must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_connect(
    store_dir: *const c_char,
    id: *const c_char,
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
        let sock_path = match broker_socket_path(std::path::Path::new(store_str), id_str) {
            Ok(p) => p,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        match run_stdio_to_socket(&sock_path) {
            Ok(()) => BM_OK,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                BM_ERR_IO
            }
        }
    })
}

pub const BM_DEPLOY_ALREADY_INSTALLED: c_int = 0;
pub const BM_DEPLOY_INSTALLED: c_int = 1;

#[repr(C)]
pub struct bm_acp_deploy_result_t {
    pub status: c_int,
    pub os: [c_char; 32],
    pub arch: [c_char; 32],
    pub acp_path: [c_char; 512],
}

fn copy_c_buf<const N: usize>(dst: &mut [c_char; N], src: &str) {
    dst.fill(0);
    let bytes = src.as_bytes();
    let copy_len = bytes.len().min(N.saturating_sub(1));
    for (i, &b) in bytes.iter().take(copy_len).enumerate() {
        dst[i] = if b == 0 { b'?' as c_char } else { b as c_char };
    }
}

/// Probes and installs an ACP harness on a remote host via its configured
/// transport command (`transport[0..transport_argc]`).
///
/// # Safety
/// `transport` must point to `transport_argc` valid NUL-terminated C strings,
/// `harness` must be a valid NUL-terminated C string, `out_result` must be
/// writable, and if `err` is non-null it must have capacity `err_cap`.
#[no_mangle]
pub unsafe extern "C" fn bm_acp_remote_install(
    transport: *const *const c_char,
    transport_argc: usize,
    harness: *const c_char,
    out_result: *mut bm_acp_deploy_result_t,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if transport.is_null() || transport_argc == 0 || out_result.is_null() {
            write_error(
                err,
                err_cap,
                "invalid argument: transport or out_result is null",
            );
            return BM_ERR_INVALID_ARG;
        }
        let harness_str = match cstr_to_str(harness, "harness") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return status_of(&e);
            }
        };
        let mut cmd = Vec::with_capacity(transport_argc);
        for i in 0..transport_argc {
            match cstr_to_str(*transport.add(i), "transport[i]") {
                Ok(s) => cmd.push(s.to_string()),
                Err(e) => {
                    write_error(err, err_cap, &e.to_string());
                    return status_of(&e);
                }
            }
        }
        match remote_install(&cmd, harness_str) {
            Ok(res) => {
                let out = &mut *out_result;
                out.status = match res.state {
                    DeployState::AlreadyInstalled => BM_DEPLOY_ALREADY_INSTALLED,
                    DeployState::Installed => BM_DEPLOY_INSTALLED,
                };
                copy_c_buf(&mut out.os, &res.os);
                copy_c_buf(&mut out.arch, &res.arch);
                copy_c_buf(&mut out.acp_path, &res.acp_path);
                BM_OK
            }
            Err(e) => {
                write_error(err, err_cap, &e);
                BM_ERR_IO
            }
        }
    })
}
