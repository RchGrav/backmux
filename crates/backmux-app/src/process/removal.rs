use super::*;
use backmux_core::api::{ProcessRef, Removal, RemovedRecord};

#[repr(C)]
struct ResultFields {
    store: [c_char; 17],
    process: [c_char; 13],
    execution: [c_char; 33],
    label: [c_char; 65],
    layouts: [c_char; 512],
    layout_count: c_int,
    layout_write_failures: c_int,
    system_store: bool,
    saved: bool,
}

unsafe extern "C" {
    fn bm_process_remove(
        directory: *const c_char,
        system_allowed: bool,
        token: *const c_char,
        docker: bool,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        context: *mut c_void,
        result: *mut ResultFields,
    ) -> c_int;
}

pub(super) fn remove(
    dir: &Path,
    system: bool,
    action: Removal,
    target: &str,
    mut admit: &dyn Fn() -> bool,
) -> Result<RemovedRecord, RecordFailure> {
    let directory =
        CString::new(dir.as_os_str().as_bytes()).map_err(|_| RecordFailure::AccessDenied)?;
    let token = CString::new(target).map_err(|_| RecordFailure::InvalidTarget)?;
    let mut result = MaybeUninit::uninit();
    let status = unsafe {
        bm_process_remove(
            directory.as_ptr(),
            system,
            token.as_ptr(),
            action == Removal::Remove,
            admission,
            ptr::from_mut(&mut admit).cast(),
            result.as_mut_ptr(),
        )
    };
    if status != 0 {
        return Err(match status {
            1 => RecordFailure::Running,
            2 => RecordFailure::Busy,
            7 => RecordFailure::UnknownState,
            9 => RecordFailure::InvalidTarget,
            12 => RecordFailure::RunChanged,
            other => record_failure(other),
        });
    }
    // The adapter initializes and terminates all strings on success.
    let out = unsafe { result.assume_init() };
    let text = |s: &[c_char]| {
        unsafe { CStr::from_ptr(s.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    let store = StoreRef::try_from(text(&out.store)).map_err(|_| RecordFailure::InvalidReceipt)?;
    let process =
        ProcessRef::try_from(text(&out.process)).map_err(|_| RecordFailure::InvalidReceipt)?;
    let execution = if out.execution[0] == 0 {
        None
    } else {
        Some(ExecutionRef {
            store: store.clone(),
            process: process.clone(),
            id: ExecutionId::try_from(text(&out.execution))
                .map_err(|_| RecordFailure::InvalidReceipt)?,
        })
    };
    Ok(RemovedRecord {
        store,
        process,
        execution,
        saved: out.saved,
        system_store: out.system_store,
        label: text(&out.label),
        layout_count: out.layout_count,
        layout_write_failures: out.layout_write_failures,
        layouts: text(&out.layouts),
    })
}

use backmux_core::api::PurgeCounts;

unsafe extern "C" {
    fn bm_process_purge(
        directory: *const c_char,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        context: *mut c_void,
        counts: *mut PurgeCounts,
        message: *mut *mut c_char,
    ) -> c_int;
}

pub(super) fn purge(
    dir: &Path,
    mut admit: &dyn Fn() -> bool,
) -> Result<(PurgeCounts, i32, String), RecordFailure> {
    let directory =
        CString::new(dir.as_os_str().as_bytes()).map_err(|_| RecordFailure::AccessDenied)?;
    let mut counts = PurgeCounts::default();
    let mut message = ptr::null_mut();
    let status = unsafe {
        bm_process_purge(
            directory.as_ptr(),
            admission,
            ptr::from_mut(&mut admit).cast(),
            &mut counts,
            &mut message,
        )
    };
    let mut diagnostics = String::new();
    if !message.is_null() {
        unsafe {
            diagnostics = CStr::from_ptr(message).to_string_lossy().into_owned();
            libc::free(message.cast());
        }
    }
    match status {
        0 | 4 => Ok((counts, status, diagnostics)),
        2 => Err(RecordFailure::Store),
        _ => Err(record_failure(status)),
    }
}
