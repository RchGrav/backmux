use super::*;
use backmux_core::api::{
    ProcessRef, RecordSource, RecordSummary, RetentionChange, RetentionItem, RetentionUpdate,
};

#[repr(C)]
struct Row {
    id: *const c_char,
    name: *const c_char,
    created_ns: i64,
    log_bytes: u64,
    recording_bytes: u64,
    log_good_bytes: u64,
    lines_good_ns: u64,
    screens_good_ns: u64,
    has_record: bool,
    saved: bool,
    keep_running: bool,
    log: bool,
    log_protected: bool,
    recording: bool,
    recording_protected: bool,
    log_incomplete: bool,
    lines_incomplete: bool,
    screens_incomplete: bool,
}

#[repr(C)]
struct Update {
    store: [c_char; 17],
    process: [c_char; 13],
    layout_write_failures: c_int,
    system_store: bool,
    previous: bool,
    index_write_failed: bool,
}

// Matches bm_retention_item in app.h.
#[repr(i32)]
enum Item {
    Recipe,
    KeepRunning,
    Log,
    Recording,
}

#[repr(C)]
struct Selection {
    store: [c_char; 17],
    recipe: [c_char; 13],
    source: [c_char; 13],
    system: bool,
}

unsafe extern "C" {
    fn bm_select_recipe(
        directory: *const c_char,
        system: bool,
        target: *const c_char,
        source: *const c_char,
        out: *mut Selection,
    ) -> c_int;
    fn bm_record_inventory(
        directory: *const c_char,
        system: bool,
        target: *const c_char,
        emit: unsafe extern "C" fn(*mut c_void, *const Row),
        context: *mut c_void,
    ) -> c_int;
    fn bm_record_retention(
        directory: *const c_char,
        system: bool,
        target: *const c_char,
        item: Item,
        keep: bool,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        context: *mut c_void,
        result: *mut Update,
    ) -> c_int;
}

type Inventory = Result<Vec<RecordSummary>, RecordFailure>;

unsafe extern "C" fn copy_row(context: *mut c_void, row: *const Row) {
    let result = &mut *context.cast::<Inventory>();
    let Ok(rows) = result else { return };
    let r = &*row;
    let text = |p| CStr::from_ptr(p).to_string_lossy().into_owned();
    let Ok(id) = ProcessRef::try_from(text(r.id)) else {
        *result = Err(RecordFailure::Store);
        return;
    };
    rows.push(RecordSummary {
        id,
        name: text(r.name),
        created_ns: r.created_ns,
        has_record: r.has_record,
        saved: r.saved,
        keep_running: r.keep_running,
        log: r.log,
        log_protected: r.log_protected,
        recording: r.recording,
        recording_protected: r.recording_protected,
        log_bytes: r.log_bytes,
        recording_bytes: r.recording_bytes,
        log_incomplete: r.log_incomplete,
        lines_incomplete: r.lines_incomplete,
        screens_incomplete: r.screens_incomplete,
        log_good_bytes: r.log_good_bytes,
        lines_good_ns: r.lines_good_ns,
        screens_good_ns: r.screens_good_ns,
    });
}

impl RecordSource for Processes {
    fn select_recipe(
        &self,
        dir: &Path,
        system: bool,
        target: &str,
        source: Option<&str>,
    ) -> Result<backmux_core::api::launch::RecordSelection, RecordFailure> {
        use backmux_core::api::launch::RecordSelection;
        let dir =
            CString::new(dir.as_os_str().as_bytes()).map_err(|_| RecordFailure::AccessDenied)?;
        let target = CString::new(target).map_err(|_| RecordFailure::InvalidTarget)?;
        let source = source
            .map(CString::new)
            .transpose()
            .map_err(|_| RecordFailure::InvalidTarget)?;
        let mut out = MaybeUninit::uninit();
        let rc = unsafe {
            bm_select_recipe(
                dir.as_ptr(),
                system,
                target.as_ptr(),
                source.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                out.as_mut_ptr(),
            )
        };
        if rc != 0 {
            return Err(if rc == 7 {
                RecordFailure::MissingItem
            } else {
                record_failure(rc)
            });
        }
        let ids = unsafe { out.assume_init() };
        let text = |s: &[c_char]| {
            unsafe { CStr::from_ptr(s.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        };
        let process =
            |s: &[c_char]| ProcessRef::try_from(text(s)).map_err(|_| RecordFailure::Store);
        Ok(RecordSelection {
            store: StoreRef::try_from(text(&ids.store)).map_err(|_| RecordFailure::Store)?,
            recipe: process(&ids.recipe)?,
            source: source.map(|_| process(&ids.source)).transpose()?,
            system: ids.system,
        })
    }

    fn inventory(&self, dir: &Path, system: bool, target: Option<&str>) -> Inventory {
        let dir =
            CString::new(dir.as_os_str().as_bytes()).map_err(|_| RecordFailure::AccessDenied)?;
        let target = target
            .map(CString::new)
            .transpose()
            .map_err(|_| RecordFailure::InvalidTarget)?;
        let mut result: Inventory = Ok(Vec::new());
        let status = unsafe {
            bm_record_inventory(
                dir.as_ptr(),
                system,
                target.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                copy_row,
                ptr::from_mut(&mut result).cast(),
            )
        };
        if status != 0 {
            return Err(record_failure(status));
        }
        result
    }

    fn retain(
        &self,
        dir: &Path,
        system: bool,
        target: &str,
        change: RetentionChange,
        mut admit: &dyn Fn() -> bool,
    ) -> Result<RetentionUpdate, RecordFailure> {
        let dir =
            CString::new(dir.as_os_str().as_bytes()).map_err(|_| RecordFailure::AccessDenied)?;
        let target = CString::new(target).map_err(|_| RecordFailure::InvalidTarget)?;
        let item = match change.item() {
            None => Item::Recipe,
            Some(RetentionItem::KeepRunning) => Item::KeepRunning,
            Some(RetentionItem::Log) => Item::Log,
            Some(RetentionItem::Recording) => Item::Recording,
        };
        let mut result = MaybeUninit::uninit();
        let status = unsafe {
            bm_record_retention(
                dir.as_ptr(),
                system,
                target.as_ptr(),
                item,
                change.keep(),
                admission,
                ptr::from_mut(&mut admit).cast(),
                result.as_mut_ptr(),
            )
        };
        if status != 0 {
            return Err(match status {
                1 => RecordFailure::Write,
                7 => RecordFailure::MissingItem,
                other => record_failure(other),
            });
        }
        // Success initializes the caller-owned receipt and terminates both IDs.
        let out = unsafe { result.assume_init() };
        let text = |s: &[c_char]| {
            unsafe { CStr::from_ptr(s.as_ptr()) }
                .to_string_lossy()
                .into_owned()
        };
        Ok(RetentionUpdate {
            store: StoreRef::try_from(text(&out.store))
                .map_err(|_| RecordFailure::InvalidReceipt)?,
            process: ProcessRef::try_from(text(&out.process))
                .map_err(|_| RecordFailure::InvalidReceipt)?,
            system_store: out.system_store,
            previous: out.previous,
            index_write_failed: out.index_write_failed,
            layout_write_failures: out.layout_write_failures.try_into().ok(),
        })
    }
}

#[no_mangle]
unsafe extern "C" fn bm_grid_change(
    directory: *const c_char,
    process: *const c_char,
    item: Item,
    keep: bool,
    message: *mut c_char,
    size: usize,
) -> c_int {
    use crate::pane_launch::{bm_pane_edit, diagnostic};
    use backmux_core::api::{Config, Host};

    if directory.is_null() || process.is_null() {
        return -1;
    }
    let item = match item {
        Item::Recipe if keep => {
            return bm_pane_edit(directory, process, ptr::null(), message, size)
        }
        Item::Recipe => None,
        Item::KeepRunning => Some(RetentionItem::KeepRunning),
        Item::Log => Some(RetentionItem::Log),
        Item::Recording => Some(RetentionItem::Recording),
    };
    let change = match item {
        None => RetentionChange::Unsave,
        Some(item) if keep => RetentionChange::Protect(item),
        Some(item) => RetentionChange::Unprotect(item),
    };
    let config = Config {
        store_dir: std::ffi::OsStr::from_bytes(CStr::from_ptr(directory).to_bytes()).into(),
        control: true,
        verbs: vec!["manager".into()],
        ..Config::default()
    };
    let mut host = match Host::open(config) {
        Ok(host) => host,
        Err(error) => {
            diagnostic(message, size, &error.to_string());
            return -1;
        }
    };
    let Ok(id) = CStr::from_ptr(process).to_str() else {
        diagnostic(message, size, "Invalid process ID.");
        return -1;
    };
    match host.change_retention(change, id) {
        Ok(receipt) => {
            diagnostic(message, size, &receipt.stderr);
            0
        }
        Err(reply) => {
            let text = reply.body["error"]["message"]
                .as_str()
                .unwrap_or("Cannot update retention.");
            diagnostic(message, size, text);
            -1
        }
    }
}
