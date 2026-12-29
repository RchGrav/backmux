//! Application FFI boundary for the event-driven `RecordIndexActor`.
//! Owns the actor handle, latest immutable `Arc<IndexSnapshot>`, and pinned
//! C-string scratch buffers lent to C until the next latch or close call.
mod actor;
mod fs_io;
mod model;
mod parse;
mod proc_watch;
mod scan;
mod snapshot;
#[cfg(test)]
mod adversarial_tests;
#[cfg(test)]
mod tests;

use actor::RecordIndexActor;
use libc::{c_char, c_int};
use model::IndexSnapshot;
use scan::StorePaths;
use std::ffi::{CStr, CString};
use std::path::PathBuf;
use std::sync::Arc;

#[repr(C)]
pub struct BmRecordStats {
    pub generation: u64,
    pub records_digest: u64,
    pub recording_bytes: u64,
    pub n_tty: i32,
    pub n_scroll: i32,
    pub n_ended: i32,
    pub need_reconcile: bool,
    pub has_links: bool,
}

#[repr(C)]
pub struct BmRecordRow {
    pub id: *const c_char,
    pub name: *const c_char,
    pub command: *const c_char,
    pub sock: *const c_char,
    pub program: *const c_char,
    pub args: *const c_char,
    pub working: *const c_char,
    pub started: *const c_char,
    pub agent: *const c_char,
    pub held_machine: *const c_char,
    pub held_addr: *const c_char,
    pub created_ns: i64,
    pub log_bytes: u64,
    pub recording_bytes: u64,
    pub run_count: u64,
    pub log_end: u64,
    pub run_ns: u64,
    pub screen_ns: u64,
    pub kind: i32,
    pub pid: i32,
    pub exit_code: i32,
    pub has_record: bool,
    pub saved: bool,
    pub keep_running: bool,
    pub lost: bool,
    pub log: bool,
    pub recording: bool,
    pub log_protected: bool,
    pub recording_protected: bool,
    pub log_gap: bool,
    pub run_gap: bool,
    pub screen_gap: bool,
    pub tty: bool,
    pub pipe: bool,
    pub shell: bool,
    pub acp: bool,
    pub runs_known: bool,
    pub held: bool,
    pub held_waiting: bool,
}

#[repr(C)]
pub struct BmRecordLayoutRow {
    pub name: *const c_char,
    pub came_from: *const c_char,
    pub autoload_zone: i32,
}

#[repr(C)]
pub struct BmRemoteRow {
    pub name: *const c_char,
    pub command: *const c_char,
    pub state: *const c_char,
    pub said: *const c_char,
    pub color: i32,
    pub linked: bool,
    pub has_entry: bool,
}

struct CRecordRow {
    id: CString,
    name: CString,
    command: CString,
    sock: CString,
    program: CString,
    args: CString,
    working: CString,
    started: CString,
    agent: CString,
    held_machine: CString,
    held_addr: CString,
}

struct CLayoutRow {
    name: CString,
    came_from: CString,
}

struct CRemoteRow {
    name: CString,
    command: CString,
    state: CString,
    said: CString,
}

#[derive(Default)]
struct CView {
    records: Vec<CRecordRow>,
    layouts: Vec<CLayoutRow>,
    autoload: [CString; 9],
    remotes: Vec<CRemoteRow>,
}

pub struct BmRecordIndex {
    actor: RecordIndexActor,
    snap: Arc<IndexSnapshot>,
    view: CView,
    empty: CString,
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

unsafe fn opt_str(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    let s = CStr::from_ptr(p).to_str().ok()?;
    (!s.is_empty()).then(|| s.to_string())
}

impl BmRecordIndex {
    fn latch(&mut self, snap: Arc<IndexSnapshot>) -> bool {
        if snap.generation == self.snap.generation {
            return false;
        }
        let records = snap
            .records
            .iter()
            .map(|r| {
                let (hm, ha) = match &r.held {
                    Some(h) => (cstr(&h.machine), cstr(&h.addr)),
                    None => (CString::default(), CString::default()),
                };
                CRecordRow {
                    id: cstr(&r.id),
                    name: cstr(&r.name),
                    command: cstr(&r.command),
                    sock: cstr(&r.detail.sock),
                    program: cstr(&r.detail.program),
                    args: cstr(&r.detail.args),
                    working: cstr(&r.detail.working),
                    started: cstr(&r.detail.started),
                    agent: cstr(&r.detail.agent),
                    held_machine: hm,
                    held_addr: ha,
                }
            })
            .collect();
        let layouts = snap
            .layouts
            .iter()
            .map(|l| CLayoutRow {
                name: cstr(&l.name),
                came_from: cstr(&l.came_from),
            })
            .collect();
        let autoload = std::array::from_fn(|i| cstr(&snap.autoload[i]));
        let remotes = snap
            .remotes
            .iter()
            .map(|r| CRemoteRow {
                name: cstr(&r.name),
                command: cstr(&r.command),
                state: cstr(&r.state),
                said: cstr(&r.said),
            })
            .collect();
        self.view = CView {
            records,
            layouts,
            autoload,
            remotes,
        };
        self.snap = snap;
        true
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_open(
    store_base: *const c_char,
    record_dir: *const c_char,
    log_dir: *const c_char,
    console_dir: *const c_char,
    home_dir: *const c_char,
    boot_id: *const c_char,
    self_id: *const c_char,
    pid_ns: u64,
) -> *mut BmRecordIndex {
    let (Some(base), Some(rec), Some(log)) =
        (opt_str(store_base), opt_str(record_dir), opt_str(log_dir))
    else {
        return std::ptr::null_mut();
    };
    let console = opt_str(console_dir)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&base).join("console"));
    let paths = StorePaths {
        links_dir: PathBuf::from(&base).join("links"),
        store_base: PathBuf::from(base),
        record_dir: PathBuf::from(rec),
        log_dir: PathBuf::from(log),
        console_dir: console,
        home_dir: opt_str(home_dir).map(PathBuf::from),
        boot_id: opt_str(boot_id),
        self_id: opt_str(self_id),
        pid_ns,
    };
    let Ok(actor) = RecordIndexActor::spawn(paths) else {
        return std::ptr::null_mut();
    };
    let snap = actor.snapshot();
    let mut handle = Box::new(BmRecordIndex {
        actor,
        snap: Arc::new(IndexSnapshot::default()),
        view: CView::default(),
        empty: CString::default(),
    });
    handle.latch(snap);
    Box::into_raw(handle)
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_close(idx: *mut BmRecordIndex) {
    if !idx.is_null() {
        drop(Box::from_raw(idx));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_fd(idx: *const BmRecordIndex) -> c_int {
    if idx.is_null() {
        return -1;
    }
    let handle = &*idx;
    handle.actor.wake_fd()
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_on_ready(idx: *mut BmRecordIndex) -> bool {
    if idx.is_null() {
        return false;
    }
    let handle = &mut *idx;
    handle.actor.drain_wake();
    let latest = handle.actor.snapshot();
    handle.latch(latest)
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_request_refresh(idx: *mut BmRecordIndex) {
    if !idx.is_null() {
        let handle = &*idx;
        handle.actor.request_refresh();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_sync_now(idx: *mut BmRecordIndex) -> bool {
    if idx.is_null() {
        return false;
    }
    let handle = &mut *idx;
    let latest = handle.actor.sync_now();
    handle.latch(latest);
    handle.snap.generation > 0
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_generation(idx: *const BmRecordIndex) -> u64 {
    if idx.is_null() {
        return 0;
    }
    let handle = &*idx;
    handle.snap.generation
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_stats(
    idx: *const BmRecordIndex,
    out: *mut BmRecordStats,
) -> bool {
    if idx.is_null() || out.is_null() {
        return false;
    }
    let s = &(*idx).snap;
    if s.generation == 0 {
        return false;
    }
    *out = BmRecordStats {
        generation: s.generation,
        records_digest: s.records_digest,
        recording_bytes: s.recording_bytes,
        n_tty: s.n_tty,
        n_scroll: s.n_scroll,
        n_ended: s.n_ended,
        need_reconcile: s.need_reconcile,
        has_links: s.has_links,
    };
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_record_count(idx: *const BmRecordIndex) -> usize {
    if idx.is_null() {
        return 0;
    }
    let handle = &*idx;
    handle.snap.records.len()
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_record_at(
    idx: *const BmRecordIndex,
    index: usize,
    out: *mut BmRecordRow,
) -> bool {
    if idx.is_null() || out.is_null() {
        return false;
    }
    let handle = &*idx;
    let (Some(r), Some(cv)) = (
        handle.snap.records.get(index),
        handle.view.records.get(index),
    ) else {
        return false;
    };
    *out = BmRecordRow {
        id: cv.id.as_ptr(),
        name: cv.name.as_ptr(),
        command: cv.command.as_ptr(),
        sock: cv.sock.as_ptr(),
        program: cv.program.as_ptr(),
        args: cv.args.as_ptr(),
        working: cv.working.as_ptr(),
        started: cv.started.as_ptr(),
        agent: cv.agent.as_ptr(),
        held_machine: cv.held_machine.as_ptr(),
        held_addr: cv.held_addr.as_ptr(),
        created_ns: r.created_ns,
        log_bytes: r.log_bytes,
        recording_bytes: r.recording_bytes,
        run_count: r.run_count,
        log_end: r.coverage.log_end,
        run_ns: r.coverage.run_ns,
        screen_ns: r.coverage.screen_ns,
        kind: r.kind,
        pid: r.pid,
        exit_code: r.detail.exit_code,
        has_record: r.has_record,
        saved: r.saved,
        keep_running: r.keep_running,
        lost: r.lost,
        log: r.log,
        recording: r.recording,
        log_protected: r.log_protected,
        recording_protected: r.recording_protected,
        log_gap: r.coverage.log_gap,
        run_gap: r.coverage.run_gap,
        screen_gap: r.coverage.screen_gap,
        tty: r.detail.tty,
        pipe: r.detail.pipe,
        shell: r.detail.shell,
        acp: r.detail.acp,
        runs_known: r.runs_known,
        held: r.held.is_some(),
        held_waiting: r.held.as_ref().is_some_and(|h| h.waiting),
    };
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_layout_count(idx: *const BmRecordIndex) -> usize {
    if idx.is_null() {
        return 0;
    }
    let handle = &*idx;
    handle.snap.layouts.len()
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_layout_at(
    idx: *const BmRecordIndex,
    index: usize,
    out: *mut BmRecordLayoutRow,
) -> bool {
    if idx.is_null() || out.is_null() {
        return false;
    }
    let handle = &*idx;
    let (Some(l), Some(cv)) = (
        handle.snap.layouts.get(index),
        handle.view.layouts.get(index),
    ) else {
        return false;
    };
    *out = BmRecordLayoutRow {
        name: cv.name.as_ptr(),
        came_from: cv.came_from.as_ptr(),
        autoload_zone: l.autoload_zone,
    };
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_autoload(
    idx: *const BmRecordIndex,
    zone_1_to_9: c_int,
) -> *const c_char {
    if idx.is_null() || !(1..=9).contains(&zone_1_to_9) {
        return c"".as_ptr();
    }
    let handle = &*idx;
    handle.view.autoload[(zone_1_to_9 - 1) as usize].as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_layout_from(
    idx: *const BmRecordIndex,
    name: *const c_char,
) -> *const c_char {
    if idx.is_null() || name.is_null() {
        return c"".as_ptr();
    }
    let handle = &*idx;
    let Ok(want) = CStr::from_ptr(name).to_str() else {
        return handle.empty.as_ptr();
    };
    for (l, cv) in handle.snap.layouts.iter().zip(handle.view.layouts.iter()) {
        if l.name == want {
            return cv.came_from.as_ptr();
        }
    }
    handle.empty.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_remote_count(idx: *const BmRecordIndex) -> usize {
    if idx.is_null() {
        return 0;
    }
    let handle = &*idx;
    handle.snap.remotes.len()
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_remote_at(
    idx: *const BmRecordIndex,
    index: usize,
    out: *mut BmRemoteRow,
) -> bool {
    if idx.is_null() || out.is_null() {
        return false;
    }
    let handle = &*idx;
    let (Some(r), Some(cv)) = (
        handle.snap.remotes.get(index),
        handle.view.remotes.get(index),
    ) else {
        return false;
    };
    *out = BmRemoteRow {
        name: cv.name.as_ptr(),
        command: cv.command.as_ptr(),
        state: cv.state.as_ptr(),
        said: cv.said.as_ptr(),
        color: r.color,
        linked: r.linked,
        has_entry: r.has_entry,
    };
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_record_index_remote_find(
    idx: *const BmRecordIndex,
    name: *const c_char,
    out: *mut BmRemoteRow,
) -> bool {
    if idx.is_null() || name.is_null() || out.is_null() {
        return false;
    }
    let handle = &*idx;
    let Ok(want) = CStr::from_ptr(name).to_str() else {
        return false;
    };
    for (i, r) in handle.snap.remotes.iter().enumerate() {
        if r.name == want {
            return bm_record_index_remote_at(idx, i, out);
        }
    }
    false
}
