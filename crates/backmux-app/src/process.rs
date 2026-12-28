//! Copy native observations before releasing the record. The descriptor
//! supplied to a watch belongs to the operation that requested it.
use backmux::api::{
    Completion, ExecutionId, ExecutionRef, ProcessObservation, ProcessRecord, ProcessSource,
    ProcessState, ProcessView, ProcessWatch, RecordFailure, StoreRef,
};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, CString},
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
    ptr,
    time::Duration,
};

mod delivery;
mod edit;
mod inbox;
mod list;
mod messages;
mod removal;
mod retention;
mod stats;
mod terminal;
mod tree;

#[repr(C)]
struct Fields {
    store: *const c_char,
    id: *const c_char,
    name: *const c_char,
    execution: *const c_char,
    recent: *const c_char,
    state: *const c_char,
    kind: *const c_char,
    details: *const c_char,
    start_ns: i64,
    pid: c_int,
    broker_pid: c_int,
    watch_pid: c_int,
    exit_code: c_int,
    term_signal: c_int,
    records_exit: bool,
    auto_remove: bool,
    console: bool,
    acp: bool,
    multi: bool,
}

extern "C" {
    fn backmux_current_boot_id(buf: *mut c_char, n: usize) -> bool;
    fn bm_agent_origin() -> c_int;
    fn bm_managed_agent_caller() -> bool;
    fn bm_caller_record(directory: *const c_char, id: *mut c_char, n: usize, execution: *mut c_char) -> c_int;
    fn bm_process_ports(
        snapshot: *mut c_void,
        items: *mut *const *const c_char,
        count: *mut usize,
        partial: *mut bool,
    ) -> c_int;
    fn bm_process_open(
        dir: *const c_char,
        token: *const c_char,
        view: ProcessView,
        out: *mut *mut c_void,
        fields: *mut Fields,
    ) -> c_int;
    fn bm_process_close(snapshot: *mut c_void);
    fn bm_process_watch_open(
        dir: *const c_char,
        pid: c_int,
        wake: c_int,
        out: *mut *mut c_void,
    ) -> c_int;
    fn bm_process_watch_wait(watch: *mut c_void, timeout_ms: c_int) -> c_int;
    fn bm_process_watch_close(watch: *mut c_void);
    fn bm_process_settle(dir: *const c_char, id: *const c_char, execution: *const c_char);
    fn bm_process_removed(
        dir: *const c_char,
        id: *const c_char,
        execution: *const c_char,
        code: *mut c_int,
        signal: *mut c_int,
    ) -> c_int;
    fn bm_process_system_directory(out: *mut c_char, cap: usize) -> c_int;
    fn bm_process_store_id(dir: *const c_char, out: *mut c_char, cap: usize) -> c_int;
}

struct Snapshot(*mut c_void);
struct Watch<'a> {
    handle: *mut c_void,
    _cancel: BorrowedFd<'a>,
}
pub(crate) struct Processes;

fn ok(code: i32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

fn invalid<T>(_: T) -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        unsafe { bm_process_close(self.0) }
    }
}
impl Drop for Watch<'_> {
    fn drop(&mut self) {
        unsafe { bm_process_watch_close(self.handle) }
    }
}

fn open<T>(
    dir: &Path,
    target: &str,
    view: ProcessView,
    read: impl FnOnce(&Fields) -> io::Result<T>,
) -> io::Result<(Snapshot, T)> {
    let dir = CString::new(dir.as_os_str().as_bytes())?;
    let name = CString::new(target)?;
    let mut snapshot = ptr::null_mut();
    let mut fields = MaybeUninit::<Fields>::uninit();
    unsafe {
        ok(bm_process_open(
            dir.as_ptr(),
            name.as_ptr(),
            view,
            &mut snapshot,
            fields.as_mut_ptr(),
        ))?;
        let lease = Snapshot(snapshot);
        Ok((lease, read(fields.assume_init_ref())?))
    }
}

impl ProcessWatch for Watch<'_> {
    fn wait(&mut self, timeout: Duration) -> io::Result<()> {
        let ms = timeout
            .as_nanos()
            .div_ceil(1_000_000)
            .min(c_int::MAX as u128) as c_int;
        ok(unsafe { bm_process_watch_wait(self.handle, ms) })
    }
}

fn record_failure(status: c_int) -> RecordFailure {
    match status {
        3 => RecordFailure::AccessDenied,
        4 => RecordFailure::Store,
        5 => RecordFailure::NotFound,
        6 => RecordFailure::Ambiguous,
        10 => RecordFailure::Cancelled,
        _ => RecordFailure::InvalidReceipt,
    }
}

unsafe extern "C" fn admission(context: *mut c_void) -> bool {
    // The adapter borrows the callback synchronously until the native operation returns.
    let admit = unsafe { *context.cast::<&dyn Fn() -> bool>() };
    admit()
}

impl ProcessSource for Processes {
    fn boot_id(&self) -> Option<String> {
        let mut buf = [0 as c_char; 128];
        // The platform routine terminates the caller-owned buffer on success.
        if !unsafe { backmux_current_boot_id(buf.as_mut_ptr(), buf.len()) } {
            return None;
        }
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_str()
            .ok()
            .map(str::to_owned)
    }

    fn agent_origin(&self) -> bool {
        unsafe { bm_agent_origin() != 0 }
    }

    fn managed_agent(&self) -> bool {
        unsafe { bm_managed_agent_caller() }
    }

    fn caller(&self, dir: &Path) -> io::Result<Option<ProcessObservation>> {
        let path = CString::new(dir.as_os_str().as_bytes())?;
        let mut bytes = [0; 65];
        let mut launch = [0; 33];
        ok(unsafe { bm_caller_record(path.as_ptr(), bytes.as_mut_ptr(), bytes.len(), launch.as_mut_ptr()) })?;
        let id = unsafe { CStr::from_ptr(bytes.as_ptr()) }.to_str().map_err(invalid)?;
        if id.is_empty() {
            return Ok(None);
        }
        let current = self.read(dir, id)?.observed;
        let execution = unsafe { CStr::from_ptr(launch.as_ptr()) }.to_str().map_err(invalid)?;
        if current.state != ProcessState::Running || current.id.id() != id
            || current.execution.as_ref().map_or("", |e| e.id.id()) != execution
        {
            return Err(invalid(()));
        }
        Ok(Some(current))
    }

    fn list(
        &self,
        dir: &Path,
        scope: backmux::api::ProcessScope,
        all: bool,
        name: Option<&str>,
        allowed: Option<&[String]>,
    ) -> io::Result<Vec<backmux::api::ProcessSummary>> {
        list::read(dir, scope, all, name, allowed)
    }

    fn system_directory(&self) -> Option<std::path::PathBuf> {
        let mut path = [0; 4096];
        unsafe {
            ok(bm_process_system_directory(path.as_mut_ptr(), path.len())).ok()?;
            Some(std::ffi::OsStr::from_bytes(CStr::from_ptr(path.as_ptr()).to_bytes()).into())
        }
    }

    fn watch<'a>(
        &self,
        dir: &Path,
        pid: i32,
        cancel: BorrowedFd<'a>,
    ) -> io::Result<Box<dyn ProcessWatch + 'a>> {
        let dir = CString::new(dir.as_os_str().as_bytes())?;
        let mut watch = ptr::null_mut();
        ok(unsafe { bm_process_watch_open(dir.as_ptr(), pid, cancel.as_raw_fd(), &mut watch) })?;
        Ok(Box::new(Watch {
            handle: watch,
            _cancel: cancel,
        }))
    }

    fn settle(&self, dir: &Path, wanted: &ExecutionRef) {
        if let (Ok(dir), Ok(id), Ok(execution)) = (
            CString::new(dir.as_os_str().as_bytes()),
            CString::new(wanted.process.id()),
            CString::new(wanted.id.id()),
        ) {
            unsafe { bm_process_settle(dir.as_ptr(), id.as_ptr(), execution.as_ptr()) }
        }
    }

    fn removed(&self, dir: &Path, wanted: &ExecutionRef) -> io::Result<Option<Completion>> {
        let dir = CString::new(dir.as_os_str().as_bytes())?;
        let id = CString::new(wanted.process.id())?;
        let execution = CString::new(wanted.id.id())?;
        let (mut code, mut signal) = (0, 0);
        let rc = unsafe {
            bm_process_removed(
                dir.as_ptr(),
                id.as_ptr(),
                execution.as_ptr(),
                &mut code,
                &mut signal,
            )
        };
        if rc == libc::ENOENT {
            return Ok(None);
        }
        ok(rc)?;
        Ok(Some(Completion {
            code: u8::try_from(code).map_err(invalid)?,
            signal: Some(u8::try_from(signal).map_err(invalid)?).filter(|v| *v > 0),
        }))
    }

    fn store_id(&self, dir: &Path) -> io::Result<StoreRef> {
        let path = CString::new(dir.as_os_str().as_bytes())?;
        let mut bytes = [0; 17];
        ok(unsafe { bm_process_store_id(path.as_ptr(), bytes.as_mut_ptr(), bytes.len()) })?;
        unsafe { CStr::from_ptr(bytes.as_ptr()) }
            .to_string_lossy()
            .into_owned()
            .try_into()
            .map_err(invalid)
    }

    fn edit(
        &self,
        dir: &Path,
        system: bool,
        action: backmux::api::RecordEdit<'_>,
        target: &str,
        admit: &dyn Fn() -> bool,
    ) -> Result<backmux::api::EditedRecord, RecordFailure> {
        edit::edit(dir, system, action, target, admit)
    }
    fn purge(
        &self,
        dir: &Path,
        admit: &dyn Fn() -> bool,
    ) -> Result<(backmux::api::PurgeCounts, i32, String), RecordFailure> {
        removal::purge(dir, admit)
    }
    fn remove(
        &self,
        dir: &Path,
        system: bool,
        action: backmux::api::Removal,
        target: &str,
        admit: &dyn Fn() -> bool,
    ) -> Result<backmux::api::RemovedRecord, RecordFailure> {
        removal::remove(dir, system, action, target, admit)
    }
    fn message_destination(&self, dir: &Path, target: &str) -> io::Result<Option<String>> {
        delivery::destination(dir, target)
    }
    fn message_route(
        &self,
        dir: &Path,
        session: Option<&str>,
        target: &str,
    ) -> io::Result<backmux::api::MessageRoute> {
        delivery::prepare(dir, session, target)
    }
    fn read_inbox(
        &self,
        dir: &Path,
        cancel: Option<BorrowedFd<'_>>,
        sink: &mut backmux::api::InboxSink<'_>,
    ) -> Result<(), backmux::api::InboxFailure> {
        inbox::read(dir, cancel, sink)
    }
    fn message_inbox(&self, dir: &Path, name: &str, from: &str, text: &str) -> io::Result<()> {
        delivery::inbox(dir, name, from, text)
    }
    fn message_wire(
        &self,
        route: &backmux::api::MessageRoute,
        safe: bool,
        text: &str,
    ) -> io::Result<Vec<u8>> {
        delivery::wire(route, safe, text)
    }

    fn messages(
        &self,
        dir: &Path,
        user_dir: &Path,
        target: &ProcessObservation,
        id: Option<&str>,
        sink: &mut backmux::api::MessageSink<'_>,
    ) -> io::Result<()> {
        messages::read(dir, user_dir, target, id, sink)
    }

    fn terminal(
        &self,
        dir: &Path,
        target: &ProcessObservation,
    ) -> io::Result<Box<dyn backmux::api::terminal::Endpoint>> {
        let (snapshot, record) = open(dir, target.id.id(), ProcessView::Observe, observation)?;
        let current = record.observed;
        if !current.console
            || current.id != target.id
            || current.store != target.store
            || current.execution != target.execution
            || current.broker_pid != target.broker_pid
            || (current.execution.is_none()
                && (current.pid != target.pid || current.start_ns != target.start_ns))
        {
            return Err(io::Error::from_raw_os_error(libc::ESTALE));
        }
        Ok(Box::new(snapshot))
    }

    fn sampler(
        &self,
        dir: &Path,
        target: &str,
    ) -> io::Result<(ProcessRecord, Box<dyn backmux::api::ResourceSampler>)> {
        let (snapshot, record) = open(dir, target, ProcessView::Observe, observation)?;
        Ok((record, Box::new(snapshot)))
    }

    fn ports(&self, dir: &Path, target: &str) -> io::Result<(ProcessRecord, Vec<String>, bool)> {
        let (snapshot, record) = open(dir, target, ProcessView::Observe, observation)?;
        let mut items = ptr::null();
        let mut count = 0;
        let mut partial = false;
        // Copy before dropping the snapshot. An empty array can have a null address.
        unsafe {
            ok(bm_process_ports(
                snapshot.0,
                &mut items,
                &mut count,
                &mut partial,
            ))?;
            let endpoints = (0..count)
                .map(|i| CStr::from_ptr(*items.add(i)).to_string_lossy().into_owned())
                .collect();
            Ok((record, endpoints, partial))
        }
    }

    fn details(
        &self,
        dir: &Path,
        target: &str,
        view: ProcessView,
    ) -> io::Result<serde_json::Value> {
        self.details_with_identity(dir, target, view)
            .map(|(_, data)| data)
    }

    fn details_with_identity(
        &self,
        dir: &Path,
        target: &str,
        view: ProcessView,
    ) -> io::Result<(Option<ProcessObservation>, serde_json::Value)> {
        if matches!(view, ProcessView::Observe) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        open(dir, target, view, |f| {
            let text = unsafe { CStr::from_ptr(f.details) }.to_string_lossy();
            Ok((
                Some(observation(f)?.observed),
                serde_json::from_str(&text).map_err(invalid)?,
            ))
        })
        .map(|(_, value)| value)
    }

    fn read(&self, dir: &Path, target: &str) -> io::Result<ProcessRecord> {
        open(dir, target, ProcessView::Observe, observation).map(|(_, record)| record)
    }
}
fn observation(f: &Fields) -> io::Result<ProcessRecord> {
    let copy = |p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    let store = StoreRef::try_from(copy(f.store)).map_err(invalid)?;
    let id = backmux::api::ProcessRef::try_from(copy(f.id)).map_err(invalid)?;
    let name = copy(f.name);
    let key = copy(f.execution);
    let execution = if key.is_empty() {
        None
    } else {
        Some(ExecutionRef {
            store: store.clone(),
            process: id.clone(),
            id: ExecutionId::try_from(key).map_err(invalid)?,
        })
    };
    let state = match unsafe { CStr::from_ptr(f.state) }.to_bytes() {
        b"created" => ProcessState::Created,
        b"running" => ProcessState::Running,
        b"exited" => ProcessState::Exited,
        b"lost" => ProcessState::Lost,
        b"failed" => ProcessState::Failed,
        b"unknown" => ProcessState::Unknown,
        _ => return Err(invalid(())),
    };
    Ok(ProcessRecord {
        acp: f.acp,
        multi: f.multi,
        observed: ProcessObservation {
            id,
            store,
            execution,
            state,
            name: (!name.is_empty()).then_some(name),
            kind: copy(f.kind),
            start_ns: (f.start_ns > 0).then(|| f.start_ns.to_string()),
            pid: (f.pid > 1).then_some(f.pid),
            broker_pid: (f.broker_pid > 1).then_some(f.broker_pid),
            exit_code: if f.exit_code < 0 {
                None
            } else {
                Some(f.exit_code.try_into().map_err(invalid)?)
            },
            term_signal: u8::try_from(f.term_signal).ok().filter(|s| *s > 0),
            records_exit: f.records_exit,
            auto_remove: f.auto_remove,
            console: f.console,
        },
        watch_pid: f.watch_pid,
        recent: copy(f.recent),
    })
}
