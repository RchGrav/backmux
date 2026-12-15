use backmux_core::api::{ProcessRow, ProcessRows, TreeFailure};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, OsStr},
    io::Write,
    os::unix::ffi::OsStrExt,
};

unsafe extern "C" {
    fn bm_tree_walk(
        snapshot: *const c_void,
        emit: unsafe extern "C" fn(*mut c_void, i32, i32, i32, i32, *const c_char),
        context: *mut c_void,
        group: *mut i32,
        session: *mut i32,
        partial: *mut bool,
    ) -> c_int;
}

unsafe extern "C" fn collect(
    ctx: *mut c_void,
    pid: i32,
    ppid: i32,
    pgid: i32,
    sid: i32,
    name: *const c_char,
) {
    if pid <= 1 {
        return;
    }
    let rows = &mut *ctx.cast::<Vec<ProcessRow>>();
    rows.push(ProcessRow {
        pid,
        ppid,
        pgid,
        sid: (sid > 0).then_some(sid),
        name: CStr::from_ptr(name).to_string_lossy().into_owned(),
        in_group: false,
    });
}

pub(super) unsafe fn tree(snapshot: *const c_void) -> Result<ProcessRows, TreeFailure> {
    let mut rows = Vec::<ProcessRow>::new();
    let (mut group, mut session, mut partial) = (0, 0, false);
    match bm_tree_walk(
        snapshot,
        collect,
        std::ptr::from_mut(&mut rows).cast(),
        &mut group,
        &mut session,
        &mut partial,
    ) {
        0 => ProcessRows::select(rows, group, session, partial),
        libc::EXDEV => Err(TreeFailure::Namespace),
        libc::ESRCH => Err(TreeFailure::Inactive),
        _ => Err(TreeFailure::Unavailable),
    }
}

#[no_mangle]
unsafe extern "C" fn bm_top_cli(
    snapshot: *const c_void,
    argc: c_int,
    argv: *const *const c_char,
) -> c_int {
    let table = match tree(snapshot) {
        Ok(table) => table,
        Err(error) => {
            let (_, message, status) = error.diagnostic();
            let _ = writeln!(std::io::stderr(), "backmux top: {message}");
            return status;
        }
    };
    let mut ps = table.ps_command(argc == 0);
    for arg in std::slice::from_raw_parts(argv, argc as usize) {
        ps.arg(OsStr::from_bytes(CStr::from_ptr(*arg).to_bytes()));
    }
    match ps.status() {
        Ok(status) => status.code().unwrap_or(3),
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "backmux top: cannot start /bin/ps: {e}");
            127
        }
    }
}
