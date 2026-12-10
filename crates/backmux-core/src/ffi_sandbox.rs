//! C FFI entry points for the host-side sandbox HTTP/HTTPS proxy & port forwarder.

use std::os::raw::{c_char, c_int};
use std::path::Path;
use std::slice;

use crate::ffi_util::{
    clear_error, cstr_to_str, ffi_catch_status, write_error, BM_ERR_INVALID_ARG, BM_ERR_IO, BM_OK,
};
use crate::sandbox::server::{reload_proxy, run_proxy_server, PortForward, ProxyServerConfig};

#[repr(C)]
pub struct bm_sandbox_port_t {
    pub host_ip: *const c_char,
    pub host_port: u16,
    pub sandbox_port: u16,
}

#[repr(C)]
pub struct bm_sandbox_proxy_cfg_t {
    pub sandbox_dir: *const c_char,
    pub network_name: *const c_char,
    pub allow_hosts: *const *const c_char,
    pub allow_host_count: usize,
    pub ports: *const bm_sandbox_port_t,
    pub port_count: usize,
    pub allow_loopback: c_int,
    pub bind_tcp_proxy: c_int,
    pub ready_fd: c_int,
    pub life_fd: c_int,
}

unsafe fn read_cstr_array(
    arr: *const *const c_char,
    count: usize,
    label: &str,
) -> Result<Vec<String>, String> {
    if count == 0 {
        return Ok(Vec::new());
    }
    if arr.is_null() {
        return Err(format!("{label} is null with non-zero count"));
    }
    let slice_ptrs = slice::from_raw_parts(arr, count);
    let mut out = Vec::with_capacity(count);
    for (idx, &p) in slice_ptrs.iter().enumerate() {
        let s = cstr_to_str(p, &format!("{label}[{idx}]")).map_err(|e| e.to_string())?;
        out.push(s.to_string());
    }
    Ok(out)
}

/// Runs the host-side sandbox proxy server until `cfg->life_fd` hits EOF.
///
/// # Safety
/// `cfg`, its string/array pointers, and `err` (if non-null) must satisfy `backmux_core.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_sandbox_proxy_run(
    cfg: *const bm_sandbox_proxy_cfg_t,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        if cfg.is_null() {
            write_error(err, err_cap, "sandbox proxy cfg is null");
            return BM_ERR_INVALID_ARG;
        }
        let c = &*cfg;
        let sandbox_dir = match cstr_to_str(c.sandbox_dir, "sandbox_dir") {
            Ok(s) => s.to_string(),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let network_name = match cstr_to_str(c.network_name, "network_name") {
            Ok(s) => s.to_string(),
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let allow_hosts = match read_cstr_array(c.allow_hosts, c.allow_host_count, "allow_hosts") {
            Ok(v) => v,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                return BM_ERR_INVALID_ARG;
            }
        };
        let mut ports = Vec::with_capacity(c.port_count);
        if c.port_count > 0 {
            if c.ports.is_null() {
                write_error(err, err_cap, "ports is null with non-zero count");
                return BM_ERR_INVALID_ARG;
            }
            let pslice = slice::from_raw_parts(c.ports, c.port_count);
            for (idx, p) in pslice.iter().enumerate() {
                let ip = match cstr_to_str(p.host_ip, &format!("ports[{idx}].host_ip")) {
                    Ok(s) => s.to_string(),
                    Err(e) => {
                        write_error(err, err_cap, &e.to_string());
                        return BM_ERR_INVALID_ARG;
                    }
                };
                ports.push(PortForward {
                    host_ip: ip,
                    host_port: p.host_port,
                    sandbox_port: p.sandbox_port,
                });
            }
        }

        match run_proxy_server(ProxyServerConfig {
            sandbox_dir: sandbox_dir.into(),
            network_name,
            allow_hosts,
            ports,
            allow_loopback: c.allow_loopback != 0,
            bind_tcp_proxy: c.bind_tcp_proxy != 0,
            ready_fd: c.ready_fd,
            life_fd: c.life_fd,
        }) {
            Ok(()) => BM_OK,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                BM_ERR_IO
            }
        }
    })
}

/// Atomically reloads a running sandbox proxy's allow-list via its `ctl.sock`.
///
/// # Safety
/// All C string pointers and `err` (if non-null) must satisfy `backmux_core.h`.
#[no_mangle]
pub unsafe extern "C" fn bm_sandbox_proxy_reload(
    ctl_sock_path: *const c_char,
    network_name: *const c_char,
    allow_hosts: *const *const c_char,
    allow_host_count: usize,
    err: *mut c_char,
    err_cap: usize,
) -> c_int {
    ffi_catch_status(err, err_cap, || {
        clear_error(err, err_cap);
        let sock = match cstr_to_str(ctl_sock_path, "ctl_sock_path") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let net = match cstr_to_str(network_name, "network_name") {
            Ok(s) => s,
            Err(e) => {
                write_error(err, err_cap, &e.to_string());
                return BM_ERR_INVALID_ARG;
            }
        };
        let hosts = match read_cstr_array(allow_hosts, allow_host_count, "allow_hosts") {
            Ok(v) => v,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                return BM_ERR_INVALID_ARG;
            }
        };
        match reload_proxy(Path::new(sock), net, &hosts) {
            Ok(()) => BM_OK,
            Err(msg) => {
                write_error(err, err_cap, &msg);
                BM_ERR_IO
            }
        }
    })
}
