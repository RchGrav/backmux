//! Application boundary for the floating Native Agent Launcher window.
//! Rust owns `LauncherPanel`, auto-MCP config generation, and FFI scratch buffers.
use backmux::launcher_panel::{LauncherAction, LauncherPanel};
use libc::c_char;
use std::ffi::{CStr, CString};
use std::path::PathBuf;

const BM_LAUNCHER_NONE: u8 = 0;
const BM_LAUNCHER_REDRAW: u8 = 1;
const BM_LAUNCHER_CLOSE: u8 = 2;
const BM_LAUNCHER_NOTICE: u8 = 3;
const BM_LAUNCHER_OPEN_PANE: u8 = 4;

#[repr(C)]
pub struct BmLauncherSpan {
    pub text: *const c_char,
    pub len: usize,
    pub role: u8,
    pub row: u16,
}

#[repr(C)]
pub struct BmLauncherFrame {
    pub title: *const c_char,
    pub title_right: *const c_char,
    pub spans: *const BmLauncherSpan,
    pub span_count: usize,
}

#[repr(C)]
pub struct BmLauncherOutcome {
    pub kind: u8,
    pub notice: *const c_char,
    pub proc_id: *const c_char,
    pub name: *const c_char,
    pub machine: *const c_char,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<BmLauncherSpan>() == 24);
    assert!(core::mem::align_of::<BmLauncherSpan>() == 8);
    assert!(core::mem::size_of::<BmLauncherFrame>() == 32);
    assert!(core::mem::align_of::<BmLauncherFrame>() == 8);
    assert!(core::mem::size_of::<BmLauncherOutcome>() == 40);
    assert!(core::mem::align_of::<BmLauncherOutcome>() == 8);
};

#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<BmLauncherSpan>() == 12);
    assert!(core::mem::align_of::<BmLauncherSpan>() == 4);
    assert!(core::mem::size_of::<BmLauncherFrame>() == 16);
    assert!(core::mem::align_of::<BmLauncherFrame>() == 4);
    assert!(core::mem::size_of::<BmLauncherOutcome>() == 20);
    assert!(core::mem::align_of::<BmLauncherOutcome>() == 4);
};

impl Default for BmLauncherOutcome {
    fn default() -> Self {
        Self {
            kind: BM_LAUNCHER_NONE,
            notice: std::ptr::null(),
            proc_id: std::ptr::null(),
            name: std::ptr::null(),
            machine: std::ptr::null(),
        }
    }
}

pub struct BmLauncher {
    panel: LauncherPanel,
    title_buf: CString,
    title_right_buf: CString,
    span_texts: Vec<CString>,
    spans: Vec<BmLauncherSpan>,
    notice_buf: CString,
    id_buf: CString,
    name_buf: CString,
    machine_buf: CString,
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

impl BmLauncher {
    fn pack(&mut self, act: LauncherAction) -> BmLauncherOutcome {
        match act {
            LauncherAction::None => BmLauncherOutcome::default(),
            LauncherAction::Redraw => BmLauncherOutcome {
                kind: BM_LAUNCHER_REDRAW,
                ..Default::default()
            },
            LauncherAction::Close => BmLauncherOutcome {
                kind: BM_LAUNCHER_CLOSE,
                ..Default::default()
            },
            LauncherAction::Notice(msg) => {
                self.notice_buf = cstring_lossy(&msg);
                BmLauncherOutcome {
                    kind: BM_LAUNCHER_NOTICE,
                    notice: self.notice_buf.as_ptr(),
                    ..Default::default()
                }
            }
            LauncherAction::OpenPane { id, name, machine } => {
                self.id_buf = cstring_lossy(&id);
                self.name_buf = cstring_lossy(&name);
                let machine_ptr = if let Some(m) = machine.filter(|s| !s.is_empty()) {
                    self.machine_buf = cstring_lossy(&m);
                    self.machine_buf.as_ptr()
                } else {
                    std::ptr::null()
                };
                BmLauncherOutcome {
                    kind: BM_LAUNCHER_OPEN_PANE,
                    proc_id: self.id_buf.as_ptr(),
                    name: self.name_buf.as_ptr(),
                    machine: machine_ptr,
                    notice: std::ptr::null(),
                }
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_open(
    store_base: *const c_char,
    initial_cwd: *const c_char,
) -> *mut BmLauncher {
    let Some(store) = opt_path(store_base) else {
        return std::ptr::null_mut();
    };
    let cwd = opt_path(initial_cwd);
    Box::into_raw(Box::new(BmLauncher {
        panel: LauncherPanel::new(store, cwd),
        title_buf: CString::default(),
        title_right_buf: CString::default(),
        span_texts: Vec::new(),
        spans: Vec::new(),
        notice_buf: CString::default(),
        id_buf: CString::default(),
        name_buf: CString::default(),
        machine_buf: CString::default(),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_close(l: *mut BmLauncher) {
    if !l.is_null() {
        drop(Box::from_raw(l));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_is_open(l: *const BmLauncher) -> bool {
    l.as_ref().is_some_and(|x| x.panel.is_open())
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_toggle(l: *mut BmLauncher, active_cwd: *const c_char) {
    if let Some(x) = l.as_mut() {
        let cwd = opt_path(active_cwd);
        x.panel.toggle(cwd.as_deref());
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_show(l: *mut BmLauncher, active_cwd: *const c_char) {
    if let Some(x) = l.as_mut() {
        let cwd = opt_path(active_cwd);
        x.panel.show(cwd.as_deref());
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_hide(l: *mut BmLauncher) {
    if let Some(x) = l.as_mut() {
        x.panel.hide();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_key(
    l: *mut BmLauncher,
    key: *const u8,
    len: usize,
) -> BmLauncherOutcome {
    let Some(x) = l.as_mut() else {
        return BmLauncherOutcome::default();
    };
    let bytes = if key.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(key, len)
    };
    let act = x.panel.handle_key(bytes);
    x.pack(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_mouse(
    l: *mut BmLauncher,
    button: u8,
    body_row: i16,
    body_col: i16,
    release: bool,
) -> BmLauncherOutcome {
    let Some(x) = l.as_mut() else {
        return BmLauncherOutcome::default();
    };
    let act = x.panel.handle_mouse(button, body_row, body_col, release);
    x.pack(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_launcher_render(
    l: *mut BmLauncher,
    body_rows: u16,
    body_cols: u16,
) -> BmLauncherFrame {
    let Some(x) = l.as_mut() else {
        return BmLauncherFrame {
            title: c"".as_ptr(),
            title_right: c"".as_ptr(),
            spans: std::ptr::null(),
            span_count: 0,
        };
    };
    let frame = x.panel.render(body_rows.max(1), body_cols.max(1));
    x.title_buf = cstring_lossy(&frame.title);
    x.title_right_buf = cstring_lossy(&frame.title_right);
    x.span_texts.clear();
    x.spans.clear();
    for sp in frame.spans {
        let cs = cstring_lossy(&sp.text);
        let len = cs.as_bytes().len();
        x.span_texts.push(cs);
        let ptr = x.span_texts.last().unwrap().as_ptr();
        x.spans.push(BmLauncherSpan {
            text: ptr,
            len,
            role: sp.role,
            row: sp.row,
        });
    }
    BmLauncherFrame {
        title: x.title_buf.as_ptr(),
        title_right: x.title_right_buf.as_ptr(),
        spans: x.spans.as_ptr(),
        span_count: x.spans.len(),
    }
}
