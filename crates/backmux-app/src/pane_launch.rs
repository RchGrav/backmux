//! Keep the launch identity until a disposable view attaches or its link closes.
use backmux_core::api::{
    launch::{LaunchMode, LaunchPlan, Termination, TerminationTarget},
    Config, ExecutionRef, Host, RecordEdit,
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
            diagnostic(error, size, &message);
            code
        }
    }
}

pub(crate) unsafe fn diagnostic(output: *mut c_char, size: usize, text: &str) {
    if output.is_null() || size == 0 {
        return;
    }
    let line = text.lines().next().unwrap_or_default();
    let mut len = line.len().min(size - 1);
    while !line.is_char_boundary(len) {
        len -= 1;
    }
    std::ptr::copy_nonoverlapping(line.as_ptr(), output.cast(), len);
    *output.add(len) = 0;
}

#[no_mangle]
pub(crate) unsafe extern "C" fn bm_pane_edit(
    directory: *const c_char,
    id: *const c_char,
    name: *const c_char,
    message: *mut c_char,
    size: usize,
) -> c_int {
    diagnostic(message, size, "");
    if directory.is_null() || id.is_null() {
        return -1;
    }
    let (Ok(target), Ok(name)) = (CStr::from_ptr(id).to_str(), optional(name)) else {
        return libc::EILSEQ;
    };
    let config = Config {
        store_dir: std::ffi::OsStr::from_bytes(CStr::from_ptr(directory).to_bytes()).into(),
        control: true,
        verbs: vec!["save".into(), "rename".into()],
        ..Config::default()
    };
    let mut host = match Host::open(config) {
        Ok(host) => host,
        Err(error) => {
            diagnostic(message, size, &error.to_string());
            return -1;
        }
    };
    let edit = name.as_deref().map_or(RecordEdit::Save, RecordEdit::Rename);
    match host.edit_process(edit, target) {
        Ok(receipt) => {
            if receipt.record.layout_write_failures > 0 {
                diagnostic(message, size, "Saved. Some layouts could not be updated.");
            }
            0
        }
        Err(reply) => {
            let text = reply.body["error"]["message"]
                .as_str()
                .unwrap_or("Cannot update the process record.");
            diagnostic(message, size, text);
            -1
        }
    }
}

#[no_mangle]
unsafe extern "C" fn bm_pane_launch_record(
    directory: *const c_char,
    target: *const c_char,
    source: *const c_char,
    cwd: *const c_char,
    launch: bool,
    started: *mut c_char,
    error: *mut c_char,
    size: usize,
) -> c_int {
    use backmux_core::api::launch::RecordAction;
    diagnostic(error, size, "");
    if directory.is_null() || target.is_null() || started.is_null() {
        return -1;
    }
    let (Ok(target), Ok(source), Ok(dir)) = (
        CStr::from_ptr(target).to_str(),
        optional(source),
        optional(cwd),
    ) else {
        return libc::EILSEQ;
    };
    let config = Config {
        store_dir: std::ffi::OsStr::from_bytes(CStr::from_ptr(directory).to_bytes()).into(),
        control: true,
        verbs: vec!["manager".into()],
        ..Config::default()
    };
    let mut host = match Host::open(config) {
        Ok(host) => host,
        Err(e) => {
            diagnostic(error, size, &e.to_string());
            return -1;
        }
    };
    let action = if launch {
        RecordAction::Launch
    } else {
        RecordAction::Relaunch
    };
    match host.launch_record(action, target, source.as_deref(), dir.as_deref()) {
        Ok(receipt) => {
            diagnostic(started, 13, receipt.start.process.id());
            0
        }
        Err(reply) => {
            diagnostic(
                error,
                size,
                reply.body["error"]["message"]
                    .as_str()
                    .unwrap_or("Cannot launch the process."),
            );
            -reply.body["error"]["cli_status"]
                .as_i64()
                .filter(|status| (1..=255).contains(status))
                .unwrap_or(1) as c_int
        }
    }
}
