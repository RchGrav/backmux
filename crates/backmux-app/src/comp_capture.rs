//! Inert C-ABI compatibility stubs for retired whole-compositor capture.
//! Per-pane canonical Pinot v8 recording (`BloodTapCore` + `BloodChunkWriter`)
//! replaces the legacy `libth::HolderCore` compositor screen recorder.

use libc::{c_char, c_int, c_void};

pub struct CompositorCapture;

impl CompositorCapture {
    pub fn mouse_timeout(&self, timeout: c_int) -> c_int {
        timeout
    }
    pub fn poll_fd_limit(&self) -> usize {
        0
    }
    pub fn register_poll(&mut self, _fds: &mut [libc::pollfd]) -> usize {
        0
    }
    pub fn dispatch_poll(&mut self, _fds: &[libc::pollfd], _console: *mut c_void) -> c_int {
        0
    }
}

#[no_mangle]
pub extern "C" fn bm_comp_capture_set_session_override(_mode: c_int) {}

#[no_mangle]
pub extern "C" fn bm_comp_capture_set_stream_path(_path: *const c_char) {}

#[no_mangle]
pub extern "C" fn bm_comp_capture_open(
    _store_base: *const c_char,
    _home: *const c_char,
    _rows: c_int,
    _cols: c_int,
) -> *mut CompositorCapture {
    std::ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn bm_comp_capture_close(_cap: *mut CompositorCapture) {}

#[no_mangle]
pub extern "C" fn bm_comp_capture_mode(_cap: *const CompositorCapture) -> c_int {
    0
}

#[no_mangle]
pub unsafe extern "C" fn bm_comp_capture_cycle(
    _cap: *mut CompositorCapture,
    _rows: c_int,
    _cols: c_int,
    notice: *mut c_char,
    notice_cap: usize,
) -> c_int {
    if !notice.is_null() && notice_cap > 0 {
        let msg = b"Compositor capture retired; per-pane Pinot v8 recording is active";
        let n = msg.len().min(notice_cap - 1);
        std::ptr::copy_nonoverlapping(msg.as_ptr(), notice.cast(), n);
        *notice.add(n) = 0;
    }
    0
}

#[no_mangle]
pub extern "C" fn bm_comp_capture_frame(
    _cap: *mut CompositorCapture,
    _with_fx: bool,
    _rows: c_int,
    _cols: c_int,
    _cells: *const c_void,
    _cursor_row: c_int,
    _cursor_col: c_int,
    _cursor_visible: bool,
    _cursor_style: c_int,
    _title: *const c_char,
) {
}

#[no_mangle]
pub extern "C" fn bm_comp_capture_mouse(
    _cap: *mut CompositorCapture,
    _sgr_b: c_int,
    _x1: c_int,
    _y1: c_int,
    _release: bool,
) {
}
