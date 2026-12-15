//! Copy the native configuration result while the caller still owns the buffers.
use backmux_core::api::{SettingAction, SettingOutcome, SettingReceipt};
use libc::{c_char, c_int, c_void};
use std::{
    ffi::{CStr, CString},
    ptr,
};

#[repr(C)]
struct Fields {
    error: *const c_char,
    value: *const c_char,
    when_unset: *const c_char,
    renamed_from: *const c_char,
    changed: bool,
}

unsafe extern "C" {
    fn bm_config_apply(
        action: c_int,
        name: *const c_char,
        value: *const c_char,
        admit: unsafe extern "C" fn(*mut c_void) -> bool,
        emit: unsafe extern "C" fn(*mut c_void, *const Fields, *const c_char),
        context: *mut c_void,
    ) -> c_int;
}

struct Call<'a> {
    admit: &'a dyn Fn() -> bool,
    result: SettingOutcome,
}

unsafe extern "C" fn admission(context: *mut c_void) -> bool {
    ((*context.cast::<Call<'_>>()).admit)()
}

unsafe extern "C" fn collect(context: *mut c_void, fields: *const Fields, message: *const c_char) {
    let result = &mut (*context.cast::<Call<'_>>()).result;
    let fields = &*fields;
    let text =
        |s: *const c_char| (!s.is_null()).then(|| CStr::from_ptr(s).to_string_lossy().into_owned());
    result.error = text(fields.error);
    let receipt = &mut result.receipt;
    receipt.stderr = text(message).unwrap_or_default();
    receipt.value = text(fields.value);
    receipt.changed = fields.changed;
    receipt.when_unset = text(fields.when_unset);
    receipt.renamed_from = text(fields.renamed_from);
    receipt.configured = match result.error.as_deref() {
        None => Some(receipt.value.is_some()),
        Some("unset") => Some(false),
        Some("invalid_saved_value") => Some(true),
        _ => None,
    };
}

pub fn apply(name: &str, action: SettingAction<'_>, admit: &dyn Fn() -> bool) -> SettingOutcome {
    let mut call = Call {
        admit,
        result: SettingOutcome {
            error: Some("invalid_value".into()),
            receipt: SettingReceipt {
                setting: name.into(),
                value: None,
                when_unset: None,
                renamed_from: None,
                configured: None,
                changed: false,
                stdout: String::new(),
                stderr: "Settings cannot contain a null character.".into(),
                cli_status: 1,
            },
        },
    };
    let Ok(key) = CString::new(name) else {
        return call.result;
    };
    let (op, value) = match action {
        SettingAction::Get => (0, None),
        SettingAction::Set(v) => {
            let Ok(value) = CString::new(v) else {
                return call.result;
            };
            (1, Some(value))
        }
        SettingAction::Unset => (2, None),
    };
    call.result.error = Some("unavailable".into());
    call.result.receipt.stderr = "Cannot open user settings.".into();
    let status = unsafe {
        bm_config_apply(
            op,
            key.as_ptr(),
            value.as_ref().map_or(ptr::null(), |v| v.as_ptr()),
            admission,
            collect,
            ptr::from_mut(&mut call).cast(),
        )
    };
    let receipt = &mut call.result.receipt;
    receipt.cli_status = status;
    if matches!(action, SettingAction::Get) {
        if let Some(value) = &receipt.value {
            receipt.stdout = format!("{value}\n");
        }
    }
    call.result
}
