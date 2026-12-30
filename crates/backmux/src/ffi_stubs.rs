//! C ABI stubs for builds without AI.
#![allow(dead_code)]

#[cfg(not(feature = "ai"))]
mod mcp_stubs {
    use std::ffi::{c_char, c_int, c_void};
    use std::ptr;

    unsafe fn set_disabled(err: *mut c_char, cap: usize) -> c_int {
        const MSG: &[u8] = b"MCP is not enabled in this build (FEAT_AI=0).\0";
        if !err.is_null() && cap > 0 {
            let n = MSG.len().min(cap);
            std::ptr::copy_nonoverlapping(MSG.as_ptr(), err.cast::<u8>(), n);
            *err.add(n - 1) = 0;
        }
        1
    }

    #[no_mangle]
    pub extern "C" fn bm_mcp_preference() -> *const c_char { c"".as_ptr() }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_check_direct(_: *const c_char, _: *const *const c_char, _: usize, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_run_server(_: *const c_void, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_run_todo_server(_: *const c_void, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_tunnel_command(_: *const c_char, _: *const *const c_char, _: usize, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_bytes(_: *mut *mut u8, len: *mut usize, err: *mut c_char, cap: usize) -> c_int {
        if !len.is_null() {
            *len = 0;
        }
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_add(_: *const c_char, _: *const c_char, _: *const c_char, _: *const *const c_char, _: usize, _: *const c_char, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_mode(_: *const c_char, _: *const c_char, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_registry_remove(_: *const c_char, _: *const c_char, err: *mut c_char, cap: usize) -> c_int {
        set_disabled(err, cap)
    }
    #[no_mangle]
    pub unsafe extern "C" fn bm_mcp_dummy_unused() -> *const c_void { ptr::null() }
}
