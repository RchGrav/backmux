//! Application boundary for the floating Backmux Web & ACME Server window.
//! Rust owns `WebPanel`, its `DirWatcher` fd, and scratch FFI buffers.
use backmux::web_panel::{WebAction, WebPanel};
use libc::{c_char, c_int};
use std::ffi::{CStr, CString};
use std::path::PathBuf;

const BM_WEB_NONE: u8 = 0;
const BM_WEB_REDRAW: u8 = 1;
const BM_WEB_CLOSE: u8 = 2;
const BM_WEB_NOTICE: u8 = 3;

#[repr(C)]
pub struct BmWebSpan {
    pub text: *const c_char,
    pub len: usize,
    pub role: u8,
    pub row: u16,
}

#[repr(C)]
pub struct BmWebFrame {
    pub title: *const c_char,
    pub title_right: *const c_char,
    pub spans: *const BmWebSpan,
    pub span_count: usize,
    pub cursor_row: i16,
    pub cursor_col: i16,
    pub cursor_visible: bool,
}

#[repr(C)]
pub struct BmWebOutcome {
    pub kind: u8,
    pub notice: *const c_char,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<BmWebSpan>() == 24);
    assert!(core::mem::align_of::<BmWebSpan>() == 8);
    assert!(core::mem::size_of::<BmWebFrame>() == 40);
    assert!(core::mem::align_of::<BmWebFrame>() == 8);
    assert!(core::mem::size_of::<BmWebOutcome>() == 16);
    assert!(core::mem::align_of::<BmWebOutcome>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<BmWebSpan>() == 12);
    assert!(core::mem::align_of::<BmWebSpan>() == 4);
    assert!(core::mem::size_of::<BmWebFrame>() == 24);
    assert!(core::mem::align_of::<BmWebFrame>() == 4);
    assert!(core::mem::size_of::<BmWebOutcome>() == 8);
    assert!(core::mem::align_of::<BmWebOutcome>() == 4);
};

impl Default for BmWebOutcome {
    fn default() -> Self {
        Self {
            kind: BM_WEB_NONE,
            notice: std::ptr::null(),
        }
    }
}

pub struct BmWeb {
    panel: WebPanel,
    title_buf: CString,
    title_right_buf: CString,
    span_texts: Vec<CString>,
    spans: Vec<BmWebSpan>,
    help_title_buf: CString,
    help_span_texts: Vec<CString>,
    help_spans: Vec<BmWebSpan>,
    notice_buf: CString,
}

fn cstring_lossy(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

unsafe fn opt_path(p: *const c_char) -> Option<PathBuf> {
    if p.is_null() {
        return None;
    }
    let s = CStr::from_ptr(p).to_str().ok()?;
    (!s.is_empty()).then(|| PathBuf::from(s))
}

impl BmWeb {
    fn pack(&mut self, act: WebAction) -> BmWebOutcome {
        match act {
            WebAction::None => BmWebOutcome::default(),
            WebAction::Redraw => BmWebOutcome {
                kind: BM_WEB_REDRAW,
                notice: std::ptr::null(),
            },
            WebAction::Close => BmWebOutcome {
                kind: BM_WEB_CLOSE,
                notice: std::ptr::null(),
            },
            WebAction::Notice(msg) => {
                self.notice_buf = cstring_lossy(&msg);
                BmWebOutcome {
                    kind: BM_WEB_NOTICE,
                    notice: self.notice_buf.as_ptr(),
                }
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_open(
    store_base: *const c_char,
    initial_cwd: *const c_char,
) -> *mut BmWeb {
    let Some(store) = opt_path(store_base) else {
        return std::ptr::null_mut();
    };
    let cwd = opt_path(initial_cwd);
    Box::into_raw(Box::new(BmWeb {
        panel: WebPanel::new(store, cwd),
        title_buf: CString::default(),
        title_right_buf: CString::default(),
        span_texts: Vec::new(),
        spans: Vec::new(),
        help_title_buf: CString::default(),
        help_span_texts: Vec::new(),
        help_spans: Vec::new(),
        notice_buf: CString::default(),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_close(web: *mut BmWeb) {
    if !web.is_null() {
        drop(Box::from_raw(web));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_watch_fd(web: *const BmWeb) -> c_int {
    web.as_ref().map_or(-1, |w| w.panel.watch_fd())
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_on_ready(web: *mut BmWeb) -> bool {
    web.as_mut().is_some_and(|w| w.panel.on_ready())
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_is_open(web: *const BmWeb) -> bool {
    web.as_ref().is_some_and(|w| w.panel.is_open())
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_is_running(web: *const BmWeb) -> bool {
    web.as_ref().is_some_and(|w| w.panel.running())
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_toggle(web: *mut BmWeb, active_cwd: *const c_char) {
    if let Some(w) = web.as_mut() {
        let cwd = opt_path(active_cwd);
        w.panel.toggle(cwd.as_deref());
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_show(web: *mut BmWeb, active_cwd: *const c_char) {
    if let Some(w) = web.as_mut() {
        let cwd = opt_path(active_cwd);
        w.panel.show(cwd.as_deref());
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_hide(web: *mut BmWeb) {
    if let Some(w) = web.as_mut() {
        w.panel.hide();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_key(
    web: *mut BmWeb,
    key: *const u8,
    len: usize,
) -> BmWebOutcome {
    if web.is_null() || key.is_null() || len == 0 {
        return BmWebOutcome::default();
    }
    let slice = std::slice::from_raw_parts(key, len);
    let act = (*web).panel.handle_key(slice);
    (*web).pack(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_mouse(
    web: *mut BmWeb,
    button: u8,
    body_row: i16,
    body_col: i16,
    release: bool,
) -> BmWebOutcome {
    if web.is_null() {
        return BmWebOutcome::default();
    }
    let act = (*web).panel.handle_mouse(
        i32::from(button),
        i32::from(body_row),
        i32::from(body_col),
        release,
    );
    (*web).pack(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_render(
    web: *mut BmWeb,
    body_rows: u16,
    body_cols: u16,
) -> BmWebFrame {
    let Some(w) = web.as_mut() else {
        return BmWebFrame {
            title: std::ptr::null(),
            title_right: std::ptr::null(),
            spans: std::ptr::null(),
            span_count: 0,
            cursor_row: -1,
            cursor_col: -1,
            cursor_visible: false,
        };
    };
    let rendered = w.panel.render(usize::from(body_rows.max(1)), usize::from(body_cols.max(1)));
    w.title_buf = cstring_lossy(&rendered.title);
    w.title_right_buf = cstring_lossy(&rendered.title_right);
    w.span_texts.clear();
    w.spans.clear();
    w.span_texts.reserve(rendered.spans.len());
    w.spans.reserve(rendered.spans.len());
    for sp in &rendered.spans {
        w.span_texts.push(cstring_lossy(&sp.text));
    }
    for (sp, cstr) in rendered.spans.iter().zip(w.span_texts.iter()) {
        w.spans.push(BmWebSpan {
            text: cstr.as_ptr(),
            len: cstr.as_bytes().len(),
            role: sp.role,
            row: sp.row,
        });
    }
    BmWebFrame {
        title: w.title_buf.as_ptr(),
        title_right: w.title_right_buf.as_ptr(),
        spans: w.spans.as_ptr(),
        span_count: w.spans.len(),
        cursor_row: rendered.cursor_row,
        cursor_col: rendered.cursor_col,
        cursor_visible: rendered.cursor_visible,
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_help_card(
    web: *mut BmWeb,
    max_rows: u16,
    max_cols: u16,
) -> BmWebFrame {
    let empty = BmWebFrame {
        title: std::ptr::null(),
        title_right: std::ptr::null(),
        spans: std::ptr::null(),
        span_count: 0,
        cursor_row: -1,
        cursor_col: -1,
        cursor_visible: false,
    };
    let Some(w) = web.as_mut() else {
        return empty;
    };
    let Some(rendered) = w.panel.render_help_card(usize::from(max_rows), usize::from(max_cols)) else {
        return empty;
    };
    w.help_title_buf = cstring_lossy(&rendered.title);
    w.help_span_texts.clear();
    w.help_spans.clear();
    for sp in &rendered.spans {
        w.help_span_texts.push(cstring_lossy(&sp.text));
    }
    for (sp, cstr) in rendered.spans.iter().zip(w.help_span_texts.iter()) {
        w.help_spans.push(BmWebSpan {
            text: cstr.as_ptr(),
            len: cstr.as_bytes().len(),
            role: sp.role,
            row: sp.row,
        });
    }
    BmWebFrame {
        title: w.help_title_buf.as_ptr(),
        title_right: c"[\u{00d7}]".as_ptr(),
        spans: w.help_spans.as_ptr(),
        span_count: w.help_spans.len(),
        cursor_row: -1,
        cursor_col: -1,
        cursor_visible: false,
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_web_close_help_card(web: *mut BmWeb) {
    if let Some(w) = web.as_mut() {
        w.panel.close_help_card();
    }
}
