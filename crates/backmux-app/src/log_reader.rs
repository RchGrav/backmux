//! Borrow the native log decoder for a bounded visit to a local log.
use backmux_core::api::{LogSink, LogSnapshot, ProcessRef};
use libc::{c_char, c_int, c_void};
use std::{
    any::Any,
    ffi::CString,
    io,
    os::unix::ffi::OsStrExt,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    path::Path,
    ptr::{self, NonNull},
};

type Sink = unsafe extern "C" fn(*mut c_void, bool, *const u8, usize) -> bool;
extern "C" {
    fn bm_log_open(dir: *const c_char, id: *const c_char, out: *mut *mut c_void) -> c_int;
    fn bm_log_visit(snapshot: *const c_void, sink: Sink, ctx: *mut c_void) -> c_int;
    fn bm_log_close(snapshot: *mut c_void);
}

struct Snapshot(NonNull<c_void>);

pub(crate) fn open(dir: &Path, id: &ProcessRef) -> io::Result<Option<Box<dyn LogSnapshot>>> {
    let path = CString::new(dir.as_os_str().as_bytes())?;
    let token = CString::new(id.id())?;
    let mut snapshot = ptr::null_mut();
    match unsafe { bm_log_open(path.as_ptr(), token.as_ptr(), &mut snapshot) } {
        0 => Ok(Some(Box::new(Snapshot(
            NonNull::new(snapshot).ok_or_else(|| io::Error::from_raw_os_error(libc::EIO))?,
        )))),
        libc::ENOENT => Ok(None),
        err => Err(io::Error::from_raw_os_error(err)),
    }
}

struct Visit<'a, 'b> {
    sink: &'a mut LogSink<'b>,
    panic: Option<Box<dyn Any + Send>>,
}

// The decoder calls the sink synchronously. Return through C before unwinding.
unsafe extern "C" fn accept(ctx: *mut c_void, stderr: bool, bytes: *const u8, n: usize) -> bool {
    let visit = &mut *ctx.cast::<Visit<'_, '_>>();
    let chunk = std::slice::from_raw_parts(bytes, n);
    match catch_unwind(AssertUnwindSafe(|| (visit.sink)(stderr, chunk))) {
        Ok(more) => more,
        Err(panic) => {
            visit.panic = Some(panic);
            false
        }
    }
}

impl LogSnapshot for Snapshot {
    fn visit(&mut self, sink: &mut LogSink<'_>) -> io::Result<()> {
        let mut call = Visit { sink, panic: None };
        let rc = unsafe { bm_log_visit(self.0.as_ptr(), accept, ptr::addr_of_mut!(call).cast()) };
        if let Some(panic) = call.panic {
            resume_unwind(panic);
        }
        if rc != 0 {
            return Err(io::Error::from_raw_os_error(rc));
        }
        Ok(())
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe { bm_log_close(self.0.as_ptr()) };
    }
}
