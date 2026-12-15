use backmux_core::api::stage::{Inspection, Stage, StageLease};
use libc::{c_char, c_int};
use std::ffi::CStr;
use std::io::{self, Error};
use std::path::Path;

unsafe fn arg<'a>(s: *const c_char) -> io::Result<&'a str> {
    if s.is_null() {
        return Err(Error::other("Missing stage argument."));
    }
    CStr::from_ptr(s).to_str().map_err(Error::other)
}

#[no_mangle]
unsafe extern "C" fn bm_stage_validate(store: *const c_char, source: *const c_char) -> bool {
    let validate = || Stage::validate_source(Path::new(arg(store)?), Path::new(arg(source)?));
    if let Err(e) = validate() {
        eprintln!("Cannot stage the project. {e}");
        return false;
    }
    true
}

#[no_mangle]
unsafe extern "C" fn bm_stage_open(
    store: *const c_char,
    id: *const c_char,
    source: *const c_char,
    dir: *mut c_char,
    cap: usize,
) -> *mut StageLease {
    let open = || -> io::Result<*mut StageLease> {
        let (directory, lease) =
            Stage::prepare(Path::new(arg(store)?), arg(id)?, Path::new(arg(source)?))?;
        let bytes = directory.as_os_str().as_encoded_bytes();
        if bytes.len() >= cap {
            return Err(Error::other("The stage path is too long."));
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr().cast(), dir, bytes.len());
        *dir.add(bytes.len()) = 0;
        Ok(Box::into_raw(Box::new(lease)))
    };
    open().unwrap_or_else(|e| {
        eprintln!("Cannot stage the project. {e}");
        std::ptr::null_mut()
    })
}

#[no_mangle]
unsafe extern "C" fn bm_stage_close(lease: *mut StageLease) {
    if !lease.is_null() {
        drop(Box::from_raw(lease));
    }
}

#[cfg(target_os = "linux")]
fn mount(s: &Stage) -> io::Result<std::ffi::CString> {
    use std::ffi::CString;
    extern "C" {
        fn backmux_stage_namespace(err: *mut c_char, cap: usize) -> c_int;
        fn backmux_sandbox_stage_mount(
            source: *const c_char,
            dir: *const c_char,
            dst: *const c_char,
            err: *mut c_char,
            cap: usize,
        ) -> c_int;
    }
    let source = CString::new(s.source().as_os_str().as_encoded_bytes())?;
    let dir = CString::new(s.directory().as_os_str().as_encoded_bytes())?;
    let dst = CString::new(s.directory().join("view").as_os_str().as_encoded_bytes())?;
    let mut err = [0; 512];
    unsafe {
        if backmux_stage_namespace(err.as_mut_ptr(), err.len()) != 0
            || backmux_sandbox_stage_mount(
                source.as_ptr(),
                dir.as_ptr(),
                dst.as_ptr(),
                err.as_mut_ptr(),
                err.len(),
            ) != 0
        {
            return Err(Error::other(
                CStr::from_ptr(err.as_ptr()).to_string_lossy().into_owned(),
            ));
        }
    }
    Ok(dst)
}

#[no_mangle]
unsafe extern "C" fn bm_stage_command(
    store: *const c_char,
    action: *const c_char,
    id: *const c_char,
    revision: *const c_char,
) -> c_int {
    let run = || -> io::Result<serde_json::Value> {
        let s = Stage::open(Path::new(arg(store)?), arg(id)?)?;
        let action = arg(action)?;
        if action == "discard" {
            s.discard()?;
            return Ok(serde_json::json!({"discarded":true}));
        }
        let _project = s.lock_source(action == "apply")?;
        #[cfg(target_os = "linux")]
        let dst = mount(&s)?;
        let result = match action {
            "review" if !revision.is_null() => arg(revision)
                .and_then(|file| s.preview(Path::new(file)))
                .map(Inspection::Review),
            "review" => s.review().map(Inspection::Review),
            "apply" => arg(revision)
                .and_then(|r| s.prepare_apply(r))
                .map(Inspection::Apply),
            _ => Err(Error::other("Unknown stage command.")),
        };
        #[cfg(target_os = "linux")]
        if libc::umount(dst.as_ptr()) != 0 {
            return Err(Error::last_os_error());
        }
        let changes = match result? {
            Inspection::Review(review) => return Ok(serde_json::to_value(review)?),
            Inspection::Apply(changes) => changes,
        };
        let result = changes.apply()?;
        let cleanup = s.discard().err().map(|e| e.to_string());
        Ok(serde_json::json!({"applied":result,"cleanup_error":cleanup}))
    };
    match run() {
        Ok(value) => {
            println!("{value}");
            0
        }
        Err(e) => {
            eprintln!("backmux sandbox: {e}");
            1
        }
    }
}
