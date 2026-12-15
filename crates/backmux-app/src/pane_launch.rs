//! Keep the launch identity until a disposable view attaches or its link closes.
use backmux_core::api::{
    launch::{LaunchMode, LaunchPlan, Termination, TerminationTarget},
    Config, ExecutionRef, Host,
};
use libc::{c_char, c_int};
use std::{ffi::CStr, os::unix::ffi::OsStrExt, path::Path};

#[repr(C)]
struct Terminal {
    directory: *const c_char,
    argv: *const *const c_char,
    cwd: *const c_char,
    name: *const c_char,
    prefix: *const c_char,
    auto_remove: bool,
    cleanup: *mut *mut ViewCleanup,
}

struct ViewCleanup {
    host: Host,
    execution: ExecutionRef,
}

#[no_mangle]
unsafe extern "C" fn bm_view_release(cleanup: *mut ViewCleanup, end: bool) {
    let mut view = Box::from_raw(cleanup);
    if end {
        let _ = view.host.terminate(
            Termination::End,
            TerminationTarget::Execution(view.execution),
        );
    }
}

unsafe fn optional(s: *const c_char) -> Result<Option<String>, std::str::Utf8Error> {
    if s.is_null() {
        return Ok(None);
    }
    let s = CStr::from_ptr(s).to_str()?;
    Ok(Some(s.to_owned()))
}

unsafe fn prepare(req: &Terminal) -> Result<LaunchPlan, std::str::Utf8Error> {
    let mut args = Vec::new();
    let mut arg = req.argv;
    while let Some(text) = optional(*arg)? {
        args.push(text);
        arg = arg.add(1);
    }
    let mut plan = LaunchPlan::new(LaunchMode::Pty, args);
    plan.name = optional(req.name)?;
    plan.rm = req.auto_remove;
    // The foreground process can leave or delete its directory before launch.
    plan.cwd = optional(req.cwd)?
        .filter(|s| Path::new(s).is_dir() && libc::access(req.cwd, libc::X_OK) == 0);
    if let Some(prefix) = optional(req.prefix)? {
        plan.env.insert("BACKMUX_PREFIX_KEY".into(), prefix);
    }
    Ok(plan)
}

unsafe fn launch(req: &Terminal, plan: LaunchPlan) -> Result<ViewCleanup, (c_int, String)> {
    let dir = std::ffi::OsStr::from_bytes(CStr::from_ptr(req.directory).to_bytes());
    let config = Config {
        store_dir: dir.into(),
        system_processes: libc::geteuid() == 0,
        control: true,
        verbs: vec!["run".into(), "detach".into(), "end".into()],
        session_id: String::new(),
        ..Config::default()
    };
    let mut host = Host::open(config).map_err(|e| (-1, e.to_string()))?;
    host.launch(plan)
        .map(|receipt| ViewCleanup {
            host,
            execution: receipt.execution,
        })
        .map_err(|reply| {
            let error = &reply.body["error"];
            let code = if error["code"] == "name_taken" {
                libc::EEXIST
            } else {
                -1
            };
            let text = error["message"]
                .as_str()
                .unwrap_or("Cannot start the terminal.");
            (code, text.to_owned())
        })
}

#[no_mangle]
unsafe extern "C" fn bm_terminal_start(
    request: *const Terminal,
    id: *mut c_char,
    capacity: usize,
    error: *mut c_char,
    size: usize,
) -> c_int {
    if !error.is_null() && size > 0 {
        *error = 0;
    }
    if request.is_null() || id.is_null() || capacity < 13 {
        return -1;
    }
    *id = 0;
    let Ok(plan) = prepare(&*request) else {
        return libc::EILSEQ;
    };
    match launch(&*request, plan) {
        Ok(view) => {
            let process = &view.execution.process;
            std::ptr::copy_nonoverlapping(process.id().as_ptr(), id.cast(), process.id().len());
            *id.add(process.id().len()) = 0;
            if !(*request).cleanup.is_null() {
                *(*request).cleanup = Box::into_raw(Box::new(view));
            }
            0
        }
        Err((code, message)) => {
            if !error.is_null() && size > 0 {
                let text = message
                    .lines()
                    .next()
                    .unwrap_or("Cannot start the terminal.");
                let mut len = text.len().min(size - 1);
                while !text.is_char_boundary(len) {
                    len -= 1;
                }
                std::ptr::copy_nonoverlapping(text.as_ptr(), error.cast(), len);
                *error.add(len) = 0;
            }
            code
        }
    }
}
