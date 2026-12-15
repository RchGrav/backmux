//! Single-use native launch adapter. No other host threads or service
//! descriptors are present when the launcher changes process-wide state.
use backmux_core::api::{
    launch::{
        CreateReceipt, LaunchMode, LaunchPlan, LaunchReceipt, Plan, Request, StartReceipt,
        MAX_REQUEST, WORKER,
    },
    ExecutionRef,
};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, CString},
    io::{self, Read},
    os::unix::process::CommandExt,
    process::Command,
    ptr,
};

pub fn start() -> io::Result<Command> {
    #[cfg(target_os = "linux")]
    let mut cmd = Command::new("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg0(WORKER);
    Ok(cmd)
}

#[repr(C)]
struct NativeBroker {
    store: *const c_char,
    name: *const c_char,
    host: *const c_char,
    cwd: *const c_char,
    agent: *const c_char,
    policy: *const c_char,
    role: *const c_char,
    system_prompt: *const c_char,
    refs: *mut *mut c_char,
    dirs: *mut *mut c_char,
    argv: *mut *mut c_char,
    ref_count: c_int,
    dir_count: c_int,
    argc: c_int,
    sandbox_mode: c_int,
    vault: bool,
    allow_system: bool,
    stage: bool,
}

#[repr(C)]
struct NativeLaunch {
    store: *const c_char,
    name: *const c_char,
    host: *const c_char,
    restart: *const c_char,
    policy: *const c_char,
    network: *const c_char,
    working: *const c_char,
    argv: *mut *mut c_char,
    env: *mut *mut c_char,
    secrets: *mut *mut c_char,
    mounts: *mut *mut c_char,
    tmpfs: *mut *mut c_char,
    ports: *mut *mut c_char,
    cols: c_int,
    rows: c_int,
    tty: bool,
    interactive: bool,
    split_output: bool,
    wait: bool,
    auto_remove: bool,
    sandbox: bool,
    read_only: bool,
    allow_system: bool,
    create: bool,
}

#[repr(C)]
struct Publication {
    store: *const c_char,
    process: *const c_char,
    execution: *const c_char,
    run_id: *const c_char,
    start_ns: i64,
    pid: c_int,
    broker_pid: c_int,
    records_exit: bool,
    auto_remove: bool,
    console: bool,
    split_output: bool,
    system_store: bool,
    already_running: bool,
    foreground: bool,
}

extern "C" {
    fn bm_launch_broker(request: *const NativeBroker, context: *mut c_void) -> c_int;
    fn bm_terminate(
        store: *const c_char,
        process: *const c_char,
        execution: *const c_char,
        system: bool,
        action: c_int,
        inactive: *mut bool,
    ) -> c_int;
    fn bm_launch_retained(
        store: *const c_char,
        process: *const c_char,
        system: bool,
        action: c_int,
        source: *const c_char,
        context: *mut c_void,
    ) -> c_int;
    fn bm_launch_start(request: *const NativeLaunch, context: *mut c_void) -> c_int;
    fn backmux_channel_write(fd: c_int, bytes: *const c_void, len: usize) -> isize;
}

// Buffers stay allocated until the native call returns. The launcher borrows
// the vectors through fork and does not free or modify the strings.
#[derive(Default)]
struct Buffers {
    strings: Vec<CString>,
    arrays: Vec<Vec<*mut c_char>>,
}

impl Buffers {
    fn string(&mut self, text: Option<&str>) -> Option<*const c_char> {
        let Some(text) = text else {
            return Some(ptr::null());
        };
        let text = CString::new(text).ok()?;
        let p = text.as_ptr();
        self.strings.push(text);
        Some(p)
    }

    fn array(&mut self, values: Vec<String>) -> Option<*mut *mut c_char> {
        let mut array = Vec::with_capacity(values.len() + 1);
        for value in values {
            array.push(self.string(Some(&value))?.cast_mut());
        }
        array.push(ptr::null_mut());
        let p = array.as_mut_ptr();
        self.arrays.push(array);
        Some(p)
    }
}

#[derive(Clone, Copy)]
enum ReceiptKind {
    Create,
    Retained,
    Launch(LaunchMode),
}

fn invoke(request: Request) -> Option<c_int> {
    request.validate().ok()?;
    let mut b = Buffers::default();
    let (p, isolation, create) = match request.plan {
        Plan::Broker(launch) => {
            let p = launch.plan;
            let q = NativeBroker {
                store: b.string(Some(request.store.id()))?,
                name: b.string(p.name.as_deref())?,
                host: b.string(p.host.as_deref())?,
                cwd: b.string(p.cwd.as_deref())?,
                agent: b.string(p.harness.as_deref())?,
                policy: b.string(launch.policy.as_deref())?,
                role: b.string(launch.operator.then_some("operator"))?,
                system_prompt: b.string(p.system_prompt.as_deref())?,
                ref_count: p.credentials.len().try_into().ok()?,
                dir_count: launch.dirs.len().try_into().ok()?,
                argc: p.command.len().try_into().ok()?,
                refs: b.array(
                    p.credentials
                        .into_iter()
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect(),
                )?,
                dirs: b.array(launch.dirs)?,
                argv: b.array(p.command)?,
                sandbox_mode: launch.sandbox.map_or(-1, c_int::from),
                vault: p.vault,
                stage: p.stage,
                allow_system: request.allow_system,
            };
            let mut kind = ReceiptKind::Launch(LaunchMode::Service);
            return Some(unsafe { bm_launch_broker(&q, ptr::addr_of_mut!(kind).cast()) });
        }
        Plan::Terminate(request) => {
            let mut inactive = false;
            let status = unsafe {
                bm_terminate(
                    b.string(Some(request.store.id()))?,
                    b.string(Some(request.process.id()))?,
                    b.string(Some(request.execution_id.as_ref().map_or("", |id| id.id())))?,
                    request.system_store,
                    request.action as c_int,
                    &mut inactive,
                )
            };
            let result = backmux_core::api::launch::TerminationResult {
                request,
                inactive,
                status,
            };
            let mut bytes = serde_json::to_vec(&result).ok()?;
            bytes.push(b'\n');
            unsafe {
                backmux_channel_write(libc::STDOUT_FILENO, bytes.as_ptr().cast(), bytes.len());
            }
            return Some(status);
        }
        Plan::Record {
            selection, action, ..
        } => {
            let mut kind = ReceiptKind::Retained;
            return Some(unsafe {
                bm_launch_retained(
                    b.string(Some(selection.store.id()))?,
                    b.string(Some(selection.recipe.id()))?,
                    selection.system,
                    action as c_int,
                    b.string(selection.source.as_ref().map(|p| p.id()))?,
                    ptr::addr_of_mut!(kind).cast(),
                )
            });
        }
        Plan::Retained {
            store,
            process,
            system,
            action,
        } => {
            let mut kind = ReceiptKind::Retained;
            return Some(unsafe {
                bm_launch_retained(
                    b.string(Some(store.id()))?,
                    b.string(Some(process.id()))?,
                    system,
                    action as c_int,
                    ptr::null(),
                    ptr::addr_of_mut!(kind).cast(),
                )
            });
        }
        Plan::Create(plan) => {
            let mode = if plan.tty {
                LaunchMode::Pty
            } else {
                LaunchMode::Job
            };
            let mut p = LaunchPlan::new(mode, plan.command);
            p.cwd = plan.cwd;
            p.name = plan.name;
            (p, None, true)
        }
        Plan::Launch { plan, isolation } => (*plan, isolation, false),
    };
    let mode = p.mode;
    let mut execution = if create {
        ReceiptKind::Create
    } else {
        ReceiptKind::Launch(mode)
    };
    let sandbox = isolation.as_ref().is_some_and(|i| i.enabled());
    let isolation = isolation.unwrap_or_default();
    let assignment = |(k, v): (String, String)| format!("{k}={v}");
    let q = NativeLaunch {
        store: b.string(Some(request.store.id()))?,
        create,
        working: b.string(if create { p.cwd.as_deref() } else { None })?,
        name: b.string(p.name.as_deref())?,
        host: b.string(p.host.as_deref())?,
        restart: b.string(p.restart.as_deref())?,
        policy: b.string(isolation.policy.as_deref())?,
        network: b.string(isolation.network.as_deref())?,
        argv: b.array(p.argv)?,
        env: b.array(p.env.into_iter().map(assignment).collect())?,
        secrets: b.array(p.credentials.into_iter().map(assignment).collect())?,
        mounts: b.array(isolation.volume)?,
        tmpfs: b.array(isolation.tmpfs)?,
        ports: b.array(isolation.port)?,
        cols: p.cols.unwrap_or(0).into(),
        rows: p.rows.unwrap_or(0).into(),
        tty: mode == LaunchMode::Pty,
        interactive: mode == LaunchMode::Pipe,
        split_output: create || matches!(mode, LaunchMode::Pipe | LaunchMode::Job),
        wait: mode == LaunchMode::Job || p.track_exit,
        auto_remove: p.rm,
        sandbox,
        read_only: isolation.read_only,
        allow_system: request.allow_system,
    };
    Some(unsafe { bm_launch_start(&q, ptr::addr_of_mut!(execution).cast()) })
}

pub fn worker() -> c_int {
    // Linux names a task launched through /proc/self/exe "exe". The broker
    // and waiter inherit this name and can outlive the worker.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"backmux".as_ptr(), 0, 0, 0);
    }
    let mut bytes = Vec::new();
    if io::stdin()
        .take(MAX_REQUEST as u64 + 1)
        .read_to_end(&mut bytes)
        .is_ok()
        && bytes.len() <= MAX_REQUEST
    {
        if let Some(code) = serde_json::from_slice(&bytes).ok().and_then(invoke) {
            return code;
        }
    }
    eprintln!("backmux: invalid launch request");
    1
}

unsafe fn receipt(kind: ReceiptKind, p: &Publication) -> Option<Vec<u8>> {
    let id = |s| CStr::from_ptr(s).to_str().ok().map(String::from);
    let store = id(p.store)?.try_into().ok()?;
    let process = id(p.process)?.try_into().ok()?;
    if matches!(kind, ReceiptKind::Create) {
        return serde_json::to_vec(&CreateReceipt {
            store,
            process,
            system_store: p.system_store,
        })
        .ok();
    };
    let raw = id(p.execution)?;
    let execution = if raw.is_empty() && p.already_running {
        None
    } else {
        Some(ExecutionRef {
            store: store.clone(),
            process: process.clone(),
            id: raw.try_into().ok()?,
        })
    };
    let ReceiptKind::Launch(mode) = kind else {
        return serde_json::to_vec(&StartReceipt {
            store,
            process,
            execution,
            system_store: p.system_store,
            already_running: p.already_running,
            foreground: p.foreground,
            records_exit: p.records_exit,
        })
        .ok();
    };
    serde_json::to_vec(&LaunchReceipt {
        mode,
        execution: execution?,
        run_id: id(p.run_id)?.try_into().ok()?,
        start_ns: p.start_ns.to_string(),
        pid: p.pid,
        broker_pid: (p.broker_pid > 0).then_some(p.broker_pid),
        records_exit: p.records_exit,
        auto_remove: p.auto_remove,
        console: p.console,
        split_output: p.split_output,
        system_store: p.system_store,
    })
    .ok()
}

// The committed record exists even if the caller disconnects. Suppress
// SIGPIPE on this write so the launcher can release its exit writer.
#[no_mangle]
unsafe extern "C" fn bm_launch_published(context: *mut c_void, publication: *const Publication) {
    let Some(mut bytes) = receipt(*context.cast::<ReceiptKind>(), &*publication) else {
        return;
    };
    bytes.push(b'\n');
    backmux_channel_write(libc::STDOUT_FILENO, bytes.as_ptr().cast(), bytes.len());
}
