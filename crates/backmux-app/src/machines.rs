//! Copy registry entries and diagnostics before the native call returns.
use backmux_core::api::{
    CachedProbe, Machine, MachineAction, MachineProbe, MachineReceipt, MachineRename,
};
use libc::{c_char, c_int, c_uint, c_void};
use std::ffi::{CStr, CString};
use std::os::fd::{AsRawFd, BorrowedFd};

#[repr(C)]
struct Row {
    machine: *const c_char,
    command: *const c_char,
    color: *const c_char,
    system: *const c_char,
    arch: *const c_char,
    link_status: *const c_char,
    protocol: c_uint,
    installed: bool,
    link_enabled: bool,
    transport: *const c_char,
}

unsafe extern "C" {
    fn bm_machine_peer_script(name: *const c_char) -> *const c_char;
    fn bm_machine_transport(
        name: *const c_char,
        emit: unsafe extern "C" fn(*mut c_void, c_int, *const *const c_char),
        context: *mut c_void,
    ) -> c_int;
    fn bm_machine_apply(
        store: *const c_void,
        action: c_int,
        name: *const c_char,
        argc: c_int,
        argv: *mut *mut c_char,
        wake_fd: c_int,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        emit: unsafe extern "C" fn(*mut c_void, *const Row),
        finish: unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            *const c_char,
            *const c_char,
            *const c_char,
            *const MachineRename,
        ),
        context: *mut c_void,
    ) -> c_int;
}

struct Call<'a> {
    link: bool,
    admit: &'a dyn Fn() -> bool,
    receipt: MachineReceipt,
    error: Option<String>,
}

unsafe extern "C" fn admission(context: *mut c_void) -> bool {
    ((*context.cast::<Call<'_>>()).admit)()
}

unsafe fn text(s: *const c_char) -> Option<String> {
    (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned())
}

unsafe extern "C" fn emit(context: *mut c_void, row: *const Row) {
    let r = &*row;
    let call = &mut *context.cast::<Call<'_>>();
    if let Some(transport) = text(r.transport) {
        let link_status = text(r.link_status);
        call.receipt.probe = Some(MachineProbe {
            system: CachedProbe {
                system: text(r.system).unwrap_or_default(),
                arch: text(r.arch).unwrap_or_default(),
                protocol: r.protocol,
                installed: r.installed,
            },
            sign_in: if transport == "ssh" {
                "passwordless"
            } else {
                "unknown"
            },
            transport,
            link_enabled: r.link_enabled,
            connected: if call.link {
                link_status.as_deref().map(|s| s == "linked")
            } else {
                None
            },
            link_status,
        });
        return;
    }
    call.receipt.machines.push(Machine {
        machine: text(r.machine).unwrap_or_default(),
        command: text(r.command).unwrap_or_default(),
        color: text(r.color).unwrap_or_default(),
        link_enabled: r.link_enabled,
        link_status: text(r.link_status),
        cached_probe: text(r.system).map(|system| CachedProbe {
            system,
            arch: text(r.arch).unwrap_or_default(),
            protocol: r.protocol,
            installed: r.installed,
        }),
    });
}

unsafe extern "C" fn finish(
    context: *mut c_void,
    error: *const c_char,
    color: *const c_char,
    output: *const c_char,
    diagnostics: *const c_char,
    rename: *const MachineRename,
) {
    let call = &mut *context.cast::<Call<'_>>();
    if let Some(r) = rename.as_ref() {
        call.receipt.rename = Some(MachineRename {
            records_updated: r.records_updated,
            records_failed: r.records_failed,
            changed: r.changed,
            incoming: r.incoming,
            reconnect_pending: r.reconnect_pending,
            incomplete: r.incomplete,
        });
    }
    call.error = text(error);
    call.receipt.color = text(color);
    call.receipt.stdout = text(output).unwrap_or_default();
    call.receipt.stderr = text(diagnostics).unwrap_or_default();
}

pub fn apply(
    action: &MachineAction,
    wake: Option<BorrowedFd<'_>>,
    admit: &dyn Fn() -> bool,
) -> (MachineReceipt, Option<String>) {
    let (op, name, args): (i32, &str, &[String]) = match action {
        MachineAction::Check(machine) => (6, machine, &[]),
        MachineAction::Link(machine) => (7, machine, &[]),
        MachineAction::List => (0, "", &[]),
        MachineAction::Color { machine, color } => (1, machine, color.as_slice()),
        MachineAction::Add { machine, command } => (2, machine, command),
        MachineAction::Remove(machine) => (3, machine, &[]),
        MachineAction::Unlink(machine) => (4, machine, &[]),
        MachineAction::Rename { machine, new_name } => (5, machine, std::slice::from_ref(new_name)),
    };
    let words = std::iter::once(name)
        .chain(args.iter().map(String::as_str))
        .map(CString::new)
        .collect::<Result<Vec<_>, _>>();
    let Ok(words) = words else {
        return (
            MachineReceipt {
                cli_status: 1,
                stderr: "Machine arguments cannot contain a null character.".into(),
                ..Default::default()
            },
            Some("invalid_operand".into()),
        );
    };
    let mut pointers: Vec<_> = words[1..].iter().map(|s| s.as_ptr().cast_mut()).collect();
    let mut call = Call {
        link: matches!(action, MachineAction::Link(_)),
        admit,
        error: Some("unavailable".into()),
        receipt: MachineReceipt {
            stderr: "Cannot open the machine registry.".into(),
            ..Default::default()
        },
    };
    call.receipt.cli_status = unsafe {
        bm_machine_apply(
            std::ptr::null(),
            op,
            words[0].as_ptr(),
            pointers.len() as c_int,
            pointers.as_mut_ptr(),
            wake.map_or(-1, |fd| fd.as_raw_fd()),
            admission,
            emit,
            finish,
            std::ptr::from_mut(&mut call).cast(),
        )
    };
    (call.receipt, call.error)
}

pub fn peer(name: &str) -> Result<std::process::Command, i32> {
    let alias = CString::new(name).map_err(|_| 1)?;
    let script = unsafe { bm_machine_peer_script(alias.as_ptr()) };
    if script.is_null() {
        return Err(1);
    }
    let words = transport(name)?;
    let (program, args) = words.split_first().ok_or(1)?;
    let mut command = std::process::Command::new(program);
    let script = unsafe { CStr::from_ptr(script) }.to_str().map_err(|_| 1)?;
    command.args(args).arg(script);
    Ok(command)
}

pub fn transport(name: &str) -> Result<Vec<String>, i32> {
    unsafe extern "C" fn copy(context: *mut c_void, argc: c_int, argv: *const *const c_char) {
        let words = std::slice::from_raw_parts(argv, argc as usize)
            .iter()
            .map(|&word| CStr::from_ptr(word).to_str().ok().map(str::to_owned))
            .collect::<Option<Vec<_>>>();
        *context.cast::<Option<Vec<String>>>() = words;
    }
    let name = CString::new(name).map_err(|_| 1)?;
    let mut words: Option<Vec<String>> = None;
    let code = unsafe { bm_machine_transport(name.as_ptr(), copy, (&raw mut words).cast()) };
    words.ok_or(code.max(1))
}

#[no_mangle]
unsafe extern "C" fn bm_machine_login_script(
    harness: *const c_char,
    out: *mut c_char,
    cap: usize,
) -> bool {
    let Ok(name) = CStr::from_ptr(harness).to_str() else {
        return false;
    };
    let Some(script) = backmux_core::acp::harnesses::remote_login_script(name) else {
        return false;
    };
    if script.len() >= cap {
        return false;
    }
    std::ptr::copy_nonoverlapping(script.as_ptr(), out.cast(), script.len());
    out.add(script.len()).write(0);
    true
}
