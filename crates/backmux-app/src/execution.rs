//! The store borrows these helpers during launch and record replacement.
use backmux::api::{Completion, ExecutionId};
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

#[no_mangle]
unsafe extern "C" fn bm_project_scope(
    cwd: *const c_char,
    argc: c_int,
    argv: *const *const c_char,
    out: *mut c_char,
    cap: usize,
) -> bool {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};
    let mut dir = Path::new(OsStr::from_bytes(CStr::from_ptr(cwd).to_bytes())).to_owned();
    // Broker launch options precede the adapter's arguments. Ordinary
    // programs supply no arguments here, even if they also accept --cwd.
    for i in 3..argc as usize {
        match CStr::from_ptr(*argv.add(i)).to_bytes() {
            b"--" => break,
            b"--host" => return false,
            b"--cwd" if i + 1 < argc as usize => {
                let value = CStr::from_ptr(*argv.add(i + 1)).to_bytes();
                dir = dir.join(OsStr::from_bytes(value));
                break;
            }
            _ => {}
        }
    }
    backmux::project::scope(&dir).is_some_and(|id| assign(out, cap, &id))
}
