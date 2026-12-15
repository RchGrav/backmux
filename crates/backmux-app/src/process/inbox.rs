//! Copy each borrowed row before the native reader advances its buffer.
use super::*;
use backmux_core::api::{InboxFailure, InboxMessage, InboxSink};

type Emit = unsafe extern "C" fn(
    *mut c_void,
    *const c_char,
    i64,
    *const c_char,
    *const c_char,
    *const c_char,
) -> bool;
extern "C" {
    fn bm_inbox_read(
        directory: *const c_char,
        wake_fd: c_int,
        emit: Emit,
        context: *mut c_void,
    ) -> c_int;
}

unsafe extern "C" fn emit(
    context: *mut c_void,
    name: *const c_char,
    timestamp: i64,
    from: *const c_char,
    text: *const c_char,
    line: *const c_char,
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // The synchronous reader borrows the sink for this call only.
        let sink = unsafe { &mut *context.cast::<&mut InboxSink<'_>>() };
        let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
        if from.is_null() {
            return sink(&name, None, "");
        }
        let message = InboxMessage {
            timestamp,
            from: unsafe { CStr::from_ptr(from) }
                .to_string_lossy()
                .into_owned(),
            text: unsafe { CStr::from_ptr(text) }
                .to_string_lossy()
                .into_owned(),
        };
        sink(
            &name,
            Some(message),
            &unsafe { CStr::from_ptr(line) }.to_string_lossy(),
        )
    }))
    .unwrap_or(false)
}

pub(super) fn read(
    dir: &Path,
    cancel: Option<BorrowedFd<'_>>,
    mut sink: &mut InboxSink<'_>,
) -> Result<(), InboxFailure> {
    let dir = CString::new(dir.as_os_str().as_bytes()).map_err(|_| InboxFailure::Read)?;
    let status = unsafe {
        bm_inbox_read(
            dir.as_ptr(),
            cancel.map_or(-1, |fd| fd.as_raw_fd()),
            emit,
            ptr::from_mut(&mut sink).cast(),
        )
    };
    Err(match status {
        0 => return Ok(()),
        1 => InboxFailure::Missing,
        2 => InboxFailure::Managed,
        3 => InboxFailure::Expired,
        5 => InboxFailure::Mark,
        6 => InboxFailure::Stopped,
        _ => InboxFailure::Read,
    })
}
