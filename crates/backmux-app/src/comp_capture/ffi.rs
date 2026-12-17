//! Thin C ABI entry points for `CompositorCapture` (`include/backmux/app.h`).

use std::ffi::CStr;
use std::path::Path;
use std::slice;
use std::sync::atomic::Ordering;

use libc::{c_char, c_int, c_void};

use super::{BackmuxCell, CaptureMode, CompositorCapture, SESSION_MODE_OVERRIDE, SESSION_STREAM_PATH};

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_set_session_override(mode: c_int) {
    SESSION_MODE_OVERRIDE.store(mode, Ordering::Relaxed);
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_set_stream_path(path: *const c_char) {
    let val = if path.is_null() {
        None
    } else {
        let s = CStr::from_ptr(path).to_string_lossy().into_owned();
        (!s.is_empty()).then_some(s)
    };
    if let Ok(mut g) = SESSION_STREAM_PATH.lock() {
        *g = val;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_open(
    store_base: *const c_char,
    home: *const c_char,
    rows: c_int,
    cols: c_int,
) -> *mut CompositorCapture {
    if store_base.is_null() {
        return std::ptr::null_mut();
    }
    let store_str = CStr::from_ptr(store_base).to_string_lossy();
    let home_cstr = (!home.is_null() && *home != 0).then(|| CStr::from_ptr(home));
    let r = u16::try_from(rows.max(1)).unwrap_or(24);
    let c = u16::try_from(cols.max(1)).unwrap_or(80);
    Box::into_raw(Box::new(CompositorCapture::open(
        Path::new(store_str.as_ref()),
        home_cstr,
        r,
        c,
    )))
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_close(cap: *mut CompositorCapture) {
    if !cap.is_null() {
        drop(Box::from_raw(cap));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_mode(cap: *const CompositorCapture) -> c_int {
    if cap.is_null() {
        0
    } else {
        (*cap).mode as c_int
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_cycle(
    cap: *mut CompositorCapture,
    rows: c_int,
    cols: c_int,
    notice: *mut c_char,
    notice_cap: usize,
) -> c_int {
    if cap.is_null() {
        return 0;
    }
    let c = &mut *cap;
    let next = match c.mode {
        CaptureMode::Off => CaptureMode::GuiNoFx,
        CaptureMode::GuiNoFx => CaptureMode::WholeWithFx,
        CaptureMode::WholeWithFx => CaptureMode::Off,
    };
    let r = u16::try_from(rows.max(1)).unwrap_or(24);
    let cl = u16::try_from(cols.max(1)).unwrap_or(80);
    let msg = match c.set_mode(next, r, cl) {
        Ok(()) => match c.mode {
            CaptureMode::Off => "Compositor capture: off".to_string(),
            CaptureMode::GuiNoFx => {
                format!("Compositor capture: GUI (no effects) -> {}", c.rec_path.display())
            }
            CaptureMode::WholeWithFx => format!(
                "Compositor capture: full + effects (session only) -> {}",
                c.rec_path.display()
            ),
        },
        Err(e) => format!("Compositor capture error: {e}"),
    };
    if !notice.is_null() && notice_cap > 0 {
        let bytes = msg.as_bytes();
        let copy_len = bytes.len().min(notice_cap - 1);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), notice.cast(), copy_len);
        *notice.add(copy_len) = 0;
    }
    c.mode as c_int
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_frame(
    cap: *mut CompositorCapture,
    with_fx: bool,
    rows: c_int,
    cols: c_int,
    cells: *const c_void,
    cursor_row: c_int,
    cursor_col: c_int,
    cursor_visible: bool,
    cursor_style: c_int,
    title: *const c_char,
) {
    if cap.is_null() || cells.is_null() || rows <= 0 || cols <= 0 {
        return;
    }
    let c = &mut *cap;
    let (Ok(r), Ok(cl)) = (u16::try_from(rows), u16::try_from(cols)) else {
        return;
    };
    let total = usize::from(r) * usize::from(cl);
    let cell_slice = slice::from_raw_parts(cells.cast::<BackmuxCell>(), total);
    let crow = u16::try_from(cursor_row.max(0)).unwrap_or(0).min(r - 1);
    let ccol = u16::try_from(cursor_col.max(0)).unwrap_or(0).min(cl - 1);
    let flags = u8::from(cursor_visible)
        | (if cursor_style == 0 || (cursor_style & 1) != 0 { 2 } else { 0 })
        | ((if cursor_style <= 2 { 0 } else if cursor_style <= 4 { 1 } else { 2 }) << 2);
    let title_str = if title.is_null() {
        ""
    } else {
        CStr::from_ptr(title).to_str().unwrap_or("")
    };
    c.on_frame(with_fx, (r, cl), cell_slice, (crow, ccol), flags, title_str);
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_mouse(
    cap: *mut CompositorCapture,
    sgr_b: c_int,
    x1: c_int,
    y1: c_int,
    release: bool,
) {
    if !cap.is_null() {
        (*cap).on_mouse(sgr_b, x1, y1, release);
    }
}
