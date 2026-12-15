use super::*;
use backmux_core::api::{EditedRecord, LaunchSetting, ProcessRef, RecordEdit};

#[repr(C)]
struct Fields {
    store: [c_char; 17],
    process: [c_char; 13],
    name: [c_char; 65],
    layout_write_failures: c_int,
    system_store: bool,
    saved: bool,
    changed: bool,
    index_write_failed: bool,
}

#[repr(C)]
struct Setting {
    key: *const c_char,
    value: *const c_char,
    args: *const *const c_char,
    count: c_int,
    unset: bool,
}

unsafe extern "C" {
    fn bm_process_setting(
        directory: *const c_char,
        system_allowed: bool,
        token: *const c_char,
        setting: *const Setting,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        context: *mut c_void,
        result: *mut Fields,
    ) -> c_int;
    fn bm_process_edit(
        directory: *const c_char,
        system_allowed: bool,
        token: *const c_char,
        name: *const c_char,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        context: *mut c_void,
        result: *mut Fields,
    ) -> c_int;
}

pub(super) fn edit(
    dir: &Path,
    system: bool,
    action: RecordEdit<'_>,
    target: &str,
    mut admit: &dyn Fn() -> bool,
) -> Result<EditedRecord, RecordFailure> {
    let directory =
        CString::new(dir.as_os_str().as_bytes()).map_err(|_| RecordFailure::AccessDenied)?;
    let token = CString::new(target).map_err(|_| RecordFailure::InvalidTarget)?;
    let mut result = MaybeUninit::uninit();
    let context = ptr::from_mut(&mut admit).cast();
    let status = if let RecordEdit::Setting(change) = action {
        let string = |v: &str| CString::new(v).map_err(|_| RecordFailure::InvalidSetting);
        let key = string(change.key())?;
        let (value, words): (_, &[String]) = match change {
            LaunchSetting::Set { value, .. } => (Some(string(value)?), &[]),
            LaunchSetting::Unset(_) => (None, &[]),
            LaunchSetting::Arguments(args) => (None, args),
        };
        let words = words
            .iter()
            .map(|v| string(v))
            .collect::<Result<Vec<_>, _>>()?;
        let args: Vec<_> = words.iter().map(|v| v.as_ptr()).collect();
        let setting = Setting {
            key: key.as_ptr(),
            value: value.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            args: args.as_ptr(),
            count: args
                .len()
                .try_into()
                .map_err(|_| RecordFailure::InvalidSetting)?,
            unset: matches!(change, LaunchSetting::Unset(_)),
        };
        // The native handler borrows all argument strings until it returns.
        unsafe {
            bm_process_setting(
                directory.as_ptr(),
                system,
                token.as_ptr(),
                &setting,
                admission,
                context,
                result.as_mut_ptr(),
            )
        }
    } else {
        let name = if let RecordEdit::Rename(s) = action {
            Some(CString::new(s).map_err(|_| RecordFailure::InvalidName)?)
        } else {
            None
        };
        unsafe {
            bm_process_edit(
                directory.as_ptr(),
                system,
                token.as_ptr(),
                name.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                admission,
                context,
                result.as_mut_ptr(),
            )
        }
    };
    if status != 0 {
        return Err(match status {
            1 => RecordFailure::Write,
            7 => RecordFailure::TerminalWrite,
            8 => RecordFailure::ReservedName,
            9 => RecordFailure::InvalidName,
            11 => RecordFailure::NameTaken,
            20 => RecordFailure::InvalidSetting,
            21 => RecordFailure::InvalidSource,
            22 => RecordFailure::InvalidDirectory,
            23 => RecordFailure::InvalidShell,
            24 => RecordFailure::RemoteShell,
            126 => RecordFailure::NotExecutable,
            127 => RecordFailure::ProgramMissing,
            other => record_failure(other),
        });
    }
    // The adapter initializes all strings before returning success.
    let out = unsafe { result.assume_init() };
    let text = |s: &[c_char]| {
        unsafe { CStr::from_ptr(s.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    };
    Ok(EditedRecord {
        store: StoreRef::try_from(text(&out.store)).map_err(|_| RecordFailure::InvalidReceipt)?,
        process: ProcessRef::try_from(text(&out.process))
            .map_err(|_| RecordFailure::InvalidReceipt)?,
        name: (out.name[0] != 0).then(|| text(&out.name)),
        saved: out.saved,
        system_store: out.system_store,
        changed: out.changed,
        index_write_failed: out.index_write_failed,
        layout_write_failures: out.layout_write_failures,
    })
}
