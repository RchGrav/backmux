//! The store borrows these helpers during launch and record replacement.
use backmux_core::api::{Completion, ExecutionId};
use libc::{c_char, c_int};
use std::ffi::CStr;

unsafe fn assign(out: *mut c_char, cap: usize, value: &str) -> bool {
    if out.is_null() || value.len() >= cap {
        return false;
    }
    std::ptr::copy_nonoverlapping(value.as_ptr(), out.cast(), value.len());
    out.add(value.len()).write(0);
    true
}

#[no_mangle]
unsafe extern "C" fn bm_execution_begin(out: *mut c_char, cap: usize) -> bool {
    ExecutionId::generate().is_ok_and(|id| assign(out, cap, id.id()))
}

unsafe fn token(id: *const c_char) -> Option<ExecutionId> {
    ExecutionId::try_from(CStr::from_ptr(id).to_str().ok()?.to_owned()).ok()
}

#[no_mangle]
unsafe extern "C" fn bm_execution_remember(
    id: *const c_char,
    prior: *const c_char,
    code: c_int,
    signal: c_int,
    out: *mut c_char,
    cap: usize,
) -> bool {
    let Ok(prior) = CStr::from_ptr(prior).to_str() else {
        return false;
    };
    let Some(id) = token(id) else { return false };
    let exit = u8::try_from(code).ok().map(|code| Completion {
        code,
        signal: u8::try_from(signal).ok().filter(|s| *s > 0),
    });
    assign(out, cap, &id.remember(prior, exit))
}

#[no_mangle]
unsafe extern "C" fn bm_execution_exit(
    id: *const c_char,
    prior: *const c_char,
    code: *mut c_int,
) -> bool {
    let Ok(prior) = CStr::from_ptr(prior).to_str() else {
        return false;
    };
    let Some(result) = token(id).and_then(|id| id.previous(prior)).flatten() else {
        return false;
    };
    *code = result.code.into();
    true
}
