use super::ok;
use backmux_core::api::{ProcessScope, ProcessSummary};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, CString},
    io,
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr,
};

#[repr(C)]
struct Row {
    id: *const c_char,
    name: *const c_char,
    kind: *const c_char,
    user: *const c_char,
    shell: *const c_char,
    command: *const c_char,
    state: *const c_char,
    argv: *const *const c_char,
    argc: c_int,
    pid: c_int,
    saved: bool,
    redacted: bool,
}

extern "C" {
    fn bm_process_list(
        directory: *const c_char,
        scope: ProcessScope,
        all: bool,
        name: *const c_char,
        emit: unsafe extern "C" fn(*mut c_void, *const Row),
        context: *mut c_void,
    ) -> c_int;
}

unsafe extern "C" fn copy_row(context: *mut c_void, row: *const Row) {
    let rows = &mut *context.cast::<Vec<ProcessSummary>>();
    let row = &*row;
    let text = |p| CStr::from_ptr(p).to_string_lossy().into_owned();
    let optional = |p: *const c_char| (!p.is_null() && *p != 0).then(|| text(p));
    rows.push(ProcessSummary {
        id: text(row.id),
        name: optional(row.name),
        r#type: optional(row.kind),
        user: optional(row.user),
        shell: optional(row.shell),
        command: optional(row.command),
        argv: (!row.redacted).then(|| {
            (0..row.argc)
                .map(|i| text(*row.argv.add(i as usize)))
                .collect()
        }),
        pid: (row.pid > 1).then_some(row.pid),
        state: text(row.state),
        saved: (!row.redacted).then_some(row.saved),
    });
}

pub(super) fn read(
    dir: &Path,
    scope: ProcessScope,
    all: bool,
    name: Option<&str>,
) -> io::Result<Vec<ProcessSummary>> {
    let dir = CString::new(dir.as_os_str().as_bytes())?;
    let name = name.map(CString::new).transpose()?;
    let mut rows = Vec::new();
    // The collector calls copy_row synchronously and releases all native rows on return.
    ok(unsafe {
        bm_process_list(
            dir.as_ptr(),
            scope,
            all,
            name.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            copy_row,
            ptr::from_mut(&mut rows).cast(),
        )
    })?;
    Ok(rows)
}
