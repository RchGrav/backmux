//! Local saved layout edits shared by the CLI, Record Manager and host.
use backmux_core::api::{LayoutEdit, LayoutFailure, LayoutReceipt};
use libc::{c_char, c_int};
use std::{
    ffi::{CStr, CString},
    io, ptr,
};

unsafe extern "C" {
    fn bm_layout_paths(home: *const c_char, resolved: *mut c_char, dir: *mut c_char) -> c_int;
    fn bm_layout_file(path: *const c_char, require_readable: bool) -> bool;
    fn backmux_valid_alias(value: *const c_char) -> bool;
    fn backmux_autoload_get(home: *const c_char, zone: c_int, name: *mut c_char, n: usize)
        -> c_int;
    fn backmux_autoload_set(home: *const c_char, name: *const c_char, zone: c_int) -> c_int;
}

fn failure(code: &'static str, message: impl Into<String>) -> LayoutFailure {
    LayoutFailure {
        code,
        message: message.into(),
    }
}

fn alias(name: &str) -> Result<CString, LayoutFailure> {
    CString::new(name)
        .ok()
        .filter(|s| unsafe { backmux_valid_alias(s.as_ptr()) })
        .ok_or_else(|| {
            failure(
                "invalid_name",
                "Choose a valid layout name. Use backmux help layout for the naming rules.",
            )
        })
}

fn startup(home: &CStr, name: &CStr) -> Result<Option<u8>, LayoutFailure> {
    let mut value = [0; 256];
    for zone in 1..=9 {
        let rc =
            unsafe { backmux_autoload_get(home.as_ptr(), zone, value.as_mut_ptr(), value.len()) };
        if rc < 0 {
            return Err(failure("read_failed", "Cannot read the startup settings."));
        }
        if rc == 0 && unsafe { CStr::from_ptr(value.as_ptr()) } == name {
            return Ok(Some(zone as u8));
        }
    }
    Ok(None)
}

// A concurrent save must never lose its file to a rename.
fn move_file(from: &CStr, to: &CStr, dest: &str) -> Result<(), LayoutFailure> {
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    Err(match err.kind() {
        io::ErrorKind::AlreadyExists => {
            failure("name_taken", format!("another layout is named {dest}"))
        }
        io::ErrorKind::NotFound => failure("not_found", "The saved layout no longer exists."),
        _ => failure("write_failed", format!("Cannot rename the layout. {err}")),
    })
}

pub fn edit(
    name: &str,
    change: LayoutEdit<'_>,
    admit: &dyn Fn() -> bool,
) -> Result<LayoutReceipt, LayoutFailure> {
    apply(None, name, change, admit)
}

fn apply(
    home: Option<&CStr>,
    name: &str,
    change: LayoutEdit<'_>,
    admit: &dyn Fn() -> bool,
) -> Result<LayoutReceipt, LayoutFailure> {
    let old = alias(name)?;
    let new_name = match change {
        LayoutEdit::Rename(new) => new,
        _ => name,
    };
    let new = alias(new_name)?;
    if matches!(change,LayoutEdit::Default(Some(z)) if !(1..=9).contains(&z)) {
        return Err(failure("invalid_zone", "Choose a zone from 1 to 9 or off."));
    }
    let mut resolved = [0; libc::PATH_MAX as usize];
    let mut dir = [0; libc::PATH_MAX as usize];
    if unsafe {
        bm_layout_paths(
            home.map_or(ptr::null(), CStr::as_ptr),
            resolved.as_mut_ptr(),
            dir.as_mut_ptr(),
        )
    } != 0
    {
        return Err(failure(
            "unavailable",
            "Cannot locate the layout directory.",
        ));
    }
    let home = home.unwrap_or_else(|| unsafe { CStr::from_ptr(resolved.as_ptr()) });
    let dir = unsafe { CStr::from_ptr(dir.as_ptr()) };
    let path =
        |alias: &CStr| CString::new([dir.to_bytes(), b"/", alias.to_bytes()].concat()).unwrap();
    let from = path(&old);
    if !matches!(change, LayoutEdit::Default(None))
        && !unsafe { bm_layout_file(from.as_ptr(), matches!(change, LayoutEdit::Default(_))) }
    {
        let e = io::Error::last_os_error();
        return Err(if e.kind() == io::ErrorKind::NotFound {
            failure("not_found", format!("no layout {name}"))
        } else {
            failure("read_failed", format!("Cannot read layout {name}. {e}"))
        });
    }
    let before = startup(home, &old)?;
    if !admit() {
        return Err(failure("cancelled", "Layout change cancelled."));
    }
    let (changed, zone, update, mut stderr) = match change {
        LayoutEdit::Rename(dest) => {
            let changed = name != dest;
            if changed {
                move_file(&from, &path(&new), dest)?;
            }
            (
                changed,
                before,
                changed && before.is_some(),
                format!("Renamed layout {name} to {dest}.\n"),
            )
        }
        LayoutEdit::Remove => {
            if unsafe { libc::unlink(from.as_ptr()) } != 0 {
                let e = io::Error::last_os_error();
                return Err(failure(
                    if e.kind() == io::ErrorKind::NotFound {
                        "not_found"
                    } else {
                        "write_failed"
                    },
                    format!("Cannot remove layout {name}. {e}"),
                ));
            }
            (
                true,
                None,
                before.is_some(),
                format!("Removed layout {name}.\n"),
            )
        }
        LayoutEdit::Default(zone) => {
            let text = match zone {
                Some(z) => format!("{name} is the default layout for zone {z}.\n"),
                None => format!("{name} is not a default layout.\n"),
            };
            (before != zone, zone, true, text)
        }
    };
    let failed = update
        && unsafe {
            backmux_autoload_set(home.as_ptr(), new.as_ptr(), zone.unwrap_or_default().into())
        } != 0;
    if failed {
        let e = io::Error::last_os_error();
        if matches!(change, LayoutEdit::Default(_)) {
            return Err(failure(
                "write_failed",
                format!("Cannot update the default layout. {e}"),
            ));
        }
        let value = zone.map_or_else(|| "off".to_string(), |z| z.to_string());
        stderr.push_str(&format!("Cannot update the startup zone. {e}. Retry with backmux layout default {new_name} {value}.\n"));
    }
    Ok(LayoutReceipt {
        previous_name: name.into(),
        name: new_name.into(),
        changed,
        removed: matches!(change, LayoutEdit::Remove),
        previous_startup_zone: before,
        startup_zone: if failed { None } else { zone },
        startup_update_failed: failed,
        stdout: String::new(),
        stderr,
        cli_status: 0,
    })
}

#[no_mangle]
unsafe extern "C" fn bm_layout_edit(
    home: *const c_char,
    name: *const c_char,
    new_name: *const c_char,
    zone: c_int,
    message: *mut c_char,
    cap: usize,
) -> c_int {
    let name = CStr::from_ptr(name).to_string_lossy();
    let edit = if !new_name.is_null() {
        LayoutEdit::Rename(CStr::from_ptr(new_name).to_str().unwrap_or(""))
    } else if zone < 0 {
        LayoutEdit::Remove
    } else {
        LayoutEdit::Default((zone != 0).then_some(zone as u8))
    };
    let (status, text) = match apply(
        (!home.is_null()).then(|| CStr::from_ptr(home)),
        &name,
        edit,
        &|| true,
    ) {
        Ok(r) => (if r.startup_update_failed { 2 } else { 0 }, r.stderr),
        Err(e) => (1, e.message),
    };
    if cap > 0 {
        let bytes = text.trim_end().as_bytes();
        let n = bytes.len().min(cap - 1);
        ptr::copy_nonoverlapping(bytes.as_ptr(), message.cast(), n);
        *message.add(n) = 0;
    }
    status
}
