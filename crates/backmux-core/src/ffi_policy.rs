//! C ABI entry points for loading permission/sandbox policies and querying
//! built-in harness skip-permission CLI flags (`bm_policy_*`).

use std::ffi::{CStr, CString};
use std::fs::File;
use std::os::raw::{c_char, c_int, c_void};
#[cfg(unix)]
use std::os::unix::io::FromRawFd;
use std::path::Path;
use std::ptr;
use std::sync::Arc;

use crate::acp::harnesses::{find_cli_harness, is_permission_conflict_arg};
use crate::acp::policy::load_policy;
use crate::acp::server_sandbox::{SandboxChild, SandboxSpawnError, SandboxSpawnFn};
use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_status, ffi_catch_val, write_error, BM_ERR_INVALID_ARG,
    BM_ERR_NOT_FOUND, BM_OK,
};

/// C representation of a loaded permission/sandbox policy.
/// Boolean fields use `-1` = unset, `0` = off, `1` = on.
#[repr(C)]
pub struct bm_policy_t {
    pub sandbox: c_int,
    pub read_only: c_int,
    pub skip_permissions: c_int,
    pub network: *mut c_char,
    pub volumes: *mut *mut c_char,
    pub volume_count: usize,
    pub tmpfs: *mut *mut c_char,
    pub tmpfs_count: usize,
    pub ports: *mut *mut c_char,
    pub port_count: usize,
    pub exclude_sections: *mut *mut c_char,
    pub exclude_section_count: usize,
}

fn opt_bool_to_c(v: Option<bool>) -> c_int {
    match v {
        None => -1,
        Some(false) => 0,
        Some(true) => 1,
    }
}

fn alloc_cstring(s: &str) -> Result<*mut c_char, String> {
    CString::new(s)
        .map(CString::into_raw)
        .map_err(|_| format!("string contains NUL byte: {s}"))
}

fn alloc_string_list(items: &[String]) -> Result<(*mut *mut c_char, usize), String> {
    if items.is_empty() {
        return Ok((ptr::null_mut(), 0));
    }
    let mut ptrs: Vec<*mut c_char> = Vec::with_capacity(items.len());
    for item in items {
        match alloc_cstring(item) {
            Ok(p) => ptrs.push(p),
            Err(e) => {
                for p in ptrs {
                    unsafe { drop(CString::from_raw(p)) };
                }
                return Err(e);
            }
        }
    }
    let len = ptrs.len();
    let boxed = ptrs.into_boxed_slice();
    Ok((Box::into_raw(boxed) as *mut *mut c_char, len))
}

unsafe fn free_string_list(ptr: *mut *mut c_char, len: usize) {
    if ptr.is_null() {
        return;
    }
    let slice = ptr::slice_from_raw_parts_mut(ptr, len);
    let boxed = Box::from_raw(slice);
    for &p in boxed.iter() {
        if !p.is_null() {
            drop(CString::from_raw(p));
        }
    }
}

/// Returns 1 if a local ACP broker with `(has_host, sandbox_mode, policy)` should
/// run sandboxed, 0 otherwise. Uses the same `policy_wants_local_sandbox` logic
/// as the Rust broker (`sandbox_mode`: 1 = `--sandbox`, 0 = `--no-sandbox`, -1 = unset).
///
/// # Safety
/// `policy` may be null; if non-null, it must point to a valid `bm_policy_t`.
#[no_mangle]
pub unsafe extern "C" fn bm_policy_wants_local_sandbox(
    has_host: c_int,
    sandbox_mode: c_int,
    policy: *const bm_policy_t,
) -> c_int {
    let explicit = match sandbox_mode {
        1 => Some(true),
        0 => Some(false),
        _ => None,
    };
    let policy_sandbox = if policy.is_null() {
        None
    } else {
        match (*policy).sandbox {
            1 => Some(true),
            0 => Some(false),
            _ => None,
        }
    };
    c_int::from(crate::acp::policy::policy_wants_local_sandbox(
        has_host != 0,
        explicit,
        policy_sandbox,
    ))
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

        let network = match &spec.network {
            Some(n) => match alloc_cstring(n) {
                Ok(p) => p,
                Err(e) => {
                    write_error(err, err_cap, &e);
                    return BM_ERR_INVALID_ARG;
                }
            },
            None => ptr::null_mut(),
        };
        let (volumes, volume_count) = match alloc_string_list(&spec.volumes) {
            Ok(v) => v,
            Err(e) => {
                if !network.is_null() {
                    drop(CString::from_raw(network));
                }
                write_error(err, err_cap, &e);
                return BM_ERR_INVALID_ARG;
            }
        };
        let (tmpfs, tmpfs_count) = match alloc_string_list(&spec.tmpfs) {
            Ok(v) => v,
            Err(e) => {
                if !network.is_null() {
                    drop(CString::from_raw(network));
                }
                free_string_list(volumes, volume_count);
                write_error(err, err_cap, &e);
                return BM_ERR_INVALID_ARG;
            }
        };
        let (ports, port_count) = match alloc_string_list(&spec.ports) {
            Ok(v) => v,
            Err(e) => {
                if !network.is_null() {
                    drop(CString::from_raw(network));
                }
                free_string_list(volumes, volume_count);
                free_string_list(tmpfs, tmpfs_count);
                write_error(err, err_cap, &e);
                return BM_ERR_INVALID_ARG;
            }
        };
        let (exclude_sections, exclude_section_count) =
            match alloc_string_list(&spec.exclude_sections) {
                Ok(v) => v,
                Err(e) => {
                    if !network.is_null() {
                        drop(CString::from_raw(network));
                    }
                    free_string_list(volumes, volume_count);
                    free_string_list(tmpfs, tmpfs_count);
                    free_string_list(ports, port_count);
                    write_error(err, err_cap, &e);
                    return BM_ERR_INVALID_ARG;
                }
            };

        let boxed = Box::new(bm_policy_t {
            sandbox: opt_bool_to_c(spec.sandbox),
            read_only: opt_bool_to_c(spec.read_only),
            skip_permissions: opt_bool_to_c(spec.skip_permissions),
            network,
            volumes,
            volume_count,
            tmpfs,
            tmpfs_count,
            ports,
            port_count,
            exclude_sections,
            exclude_section_count,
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
    let boxed = Box::from_raw(policy);
    if !boxed.network.is_null() {
        drop(CString::from_raw(boxed.network));
    }
    free_string_list(boxed.volumes, boxed.volume_count);
    free_string_list(boxed.tmpfs, boxed.tmpfs_count);
    free_string_list(boxed.ports, boxed.port_count);
    free_string_list(boxed.exclude_sections, boxed.exclude_section_count);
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

/// C result struct populated by `bm_acp_sandbox_spawn_fn`.
#[repr(C)]
pub struct bm_acp_sandbox_child_t {
    pub pid: c_int,
    pub stdin_fd: c_int,
    pub stdout_fd: c_int,
    pub stderr_fd: c_int,
    pub life_fd: c_int,
}

/// C callback for spawning an ACP harness child inside Backmux's sandbox.
pub type BmAcpSandboxSpawnFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    id: *const c_char,
    cwd: *const c_char,
    policy_name: *const c_char,
    mcp_bridge_dir: *const c_char,
    argv: *const *const c_char,
    argc: usize,
    env_pairs: *const *const c_char,
    env_count: usize,
    out: *mut bm_acp_sandbox_child_t,
    err: *mut c_char,
    err_cap: usize,
) -> c_int;

#[derive(Clone, Copy)]
struct SendPtr(*mut c_void);
unsafe impl Send for SendPtr {}
unsafe impl Sync for SendPtr {}

/// Wraps a C `BmAcpSandboxSpawnFn` callback into a Rust `SandboxSpawnFn`.
pub(crate) fn wrap_c_sandbox_spawner(
    func: BmAcpSandboxSpawnFn,
    ctx: *mut c_void,
) -> SandboxSpawnFn {
    let ctx_ptr = SendPtr(ctx);
    Arc::new(move |id, cwd, policy_name, mcp_bridge_dir, argv, env_pairs| {
        let c_id = CString::new(id)
            .map_err(|_| SandboxSpawnError::Fatal("invalid broker id".into()))?;
        let c_cwd = cwd
            .map(CString::new)
            .transpose()
            .map_err(|_| SandboxSpawnError::Fatal("invalid cwd".into()))?;
        let c_pol = policy_name
            .map(CString::new)
            .transpose()
            .map_err(|_| SandboxSpawnError::Fatal("invalid policy name".into()))?;
        let c_bridge = mcp_bridge_dir
            .map(CString::new)
            .transpose()
            .map_err(|_| SandboxSpawnError::Fatal("invalid mcp bridge dir".into()))?;
        let c_argv: Vec<CString> = argv
            .iter()
            .map(|s| CString::new(s.as_str()))
            .collect::<Result<_, _>>()
            .map_err(|_| SandboxSpawnError::Fatal("invalid argv".into()))?;
        let mut argv_ptrs: Vec<*const c_char> = c_argv.iter().map(|s| s.as_ptr()).collect();
        argv_ptrs.push(ptr::null());
        let c_env: Vec<CString> = env_pairs
            .iter()
            .map(|(k, v)| CString::new(format!("{k}={v}")))
            .collect::<Result<_, _>>()
            .map_err(|_| SandboxSpawnError::Fatal("invalid env pair".into()))?;
        let env_ptrs: Vec<*const c_char> = c_env.iter().map(|s| s.as_ptr()).collect();

        let mut out = bm_acp_sandbox_child_t {
            pid: 0,
            stdin_fd: -1,
            stdout_fd: -1,
            stderr_fd: -1,
            life_fd: -1,
        };
        let mut err_buf = [0 as c_char; 512];
        let raw_ctx = {
            let p = ctx_ptr;
            p.0
        };
        let rc = unsafe {
            func(
                raw_ctx,
                c_id.as_ptr(),
                c_cwd.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                c_pol.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                c_bridge.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                argv_ptrs.as_ptr(),
                c_argv.len(),
                if env_ptrs.is_empty() {
                    ptr::null()
                } else {
                    env_ptrs.as_ptr()
                },
                env_ptrs.len(),
                &mut out,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if rc == 0 {
            #[cfg(unix)]
            {
                if out.stdin_fd < 0 || out.stdout_fd < 0 || out.stderr_fd < 0 {
                    if out.stdin_fd >= 0 { unsafe { let _ = File::from_raw_fd(out.stdin_fd); } }
                    if out.stdout_fd >= 0 { unsafe { let _ = File::from_raw_fd(out.stdout_fd); } }
                    if out.stderr_fd >= 0 { unsafe { let _ = File::from_raw_fd(out.stderr_fd); } }
                    if out.life_fd >= 0 { unsafe { let _ = File::from_raw_fd(out.life_fd); } }
                    return Err(SandboxSpawnError::Fatal(
                        "sandbox spawner returned invalid stdio file descriptor".into(),
                    ));
                }
                let stdin = unsafe { File::from_raw_fd(out.stdin_fd) };
                let stdout = unsafe { File::from_raw_fd(out.stdout_fd) };
                let stderr = unsafe { File::from_raw_fd(out.stderr_fd) };
                let life_fd = (out.life_fd >= 0).then(|| unsafe { File::from_raw_fd(out.life_fd) });
                return Ok(SandboxChild {
                    pid: out.pid,
                    stdin,
                    stdout,
                    stderr,
                    life_fd,
                });
            }
            #[cfg(not(unix))]
            return Err(SandboxSpawnError::Unavailable(
                "sandbox requires Unix".into(),
            ));
        }
        err_buf[err_buf.len() - 1] = 0;
        let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let detail = if msg.is_empty() {
            "sandbox failed to start".to_string()
        } else {
            msg
        };
        if rc == 1 {
            Err(SandboxSpawnError::Unavailable(detail))
        } else {
            Err(SandboxSpawnError::Fatal(detail))
        }
    })
}
