//! Application boundary for the floating ACP file changes inbox.
//! Rust owns the `ChangesInbox`, its `inotify`/`kqueue` watch descriptor, and
//! the scratch buffers lent across each `bm_changes_*` FFI call.

use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};

use backmux::agents_panel::AgentsPanel;
use backmux::changes_inbox::InboxAction;
use libc::{c_char, c_int};

const BM_CHANGES_NONE: c_int = 0;
const BM_CHANGES_REDRAW: c_int = 1;
const BM_CHANGES_CLOSE: c_int = 2;
const BM_CHANGES_NOTICE: c_int = 3;
const BM_CHANGES_EDIT: c_int = 4;

#[repr(C)]
pub struct BmChangesBar {
    pub total_agents: usize,
    pub total_files: usize,
    pub unread_agents: usize,
    pub open: bool,
}

#[repr(C)]
pub struct BmChangesSpan {
    pub text: *const c_char,
    pub len: usize,
    pub role: u8,
    pub row: u16,
}

#[repr(C)]
pub struct BmChangesFrame {
    pub title: *const c_char,
    pub spans: *const BmChangesSpan,
    pub span_count: usize,
}

#[repr(C)]
pub struct BmChangesOutcome {
    pub kind: c_int,
    pub notice: *const c_char,
    pub cwd: *const c_char,
    pub name: *const c_char,
    pub argv: *const *const c_char,
}

impl Default for BmChangesOutcome {
    fn default() -> Self {
        Self {
            kind: BM_CHANGES_NONE,
            notice: std::ptr::null(),
            cwd: std::ptr::null(),
            name: std::ptr::null(),
            argv: std::ptr::null(),
        }
    }
}

pub struct BmChanges {
    inbox: AgentsPanel,
    title_buf: CString,
    span_texts: Vec<CString>,
    spans: Vec<BmChangesSpan>,
    notice_buf: CString,
    cwd_buf: CString,
    name_buf: CString,
    argv_strs: Vec<CString>,
    argv_ptrs: Vec<*const c_char>,
}

fn cstring_lossy(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

unsafe fn opt_path<'a>(p: *const c_char) -> Option<&'a Path> {
    if p.is_null() {
        return None;
    }
    let s = CStr::from_ptr(p).to_str().ok()?;
    (!s.is_empty()).then(|| Path::new(s))
}

impl BmChanges {
    fn pack_outcome(&mut self, act: InboxAction) -> BmChangesOutcome {
        match act {
            InboxAction::None => BmChangesOutcome::default(),
            InboxAction::Redraw => BmChangesOutcome {
                kind: BM_CHANGES_REDRAW,
                ..Default::default()
            },
            InboxAction::Close => BmChangesOutcome {
                kind: BM_CHANGES_CLOSE,
                ..Default::default()
            },
            InboxAction::Notice(msg) => {
                self.notice_buf = cstring_lossy(&msg);
                BmChangesOutcome {
                    kind: BM_CHANGES_NOTICE,
                    notice: self.notice_buf.as_ptr(),
                    ..Default::default()
                }
            }
            InboxAction::OpenEditor(ed) => {
                self.cwd_buf = cstring_lossy(&ed.cwd.to_string_lossy());
                self.name_buf = cstring_lossy(&ed.pane_name);
                self.argv_strs = ed.argv.iter().map(|w| cstring_lossy(w)).collect();
                self.argv_ptrs = self.argv_strs.iter().map(|c| c.as_ptr()).collect();
                self.argv_ptrs.push(std::ptr::null());
                BmChangesOutcome {
                    kind: BM_CHANGES_EDIT,
                    notice: std::ptr::null(),
                    cwd: self.cwd_buf.as_ptr(),
                    name: self.name_buf.as_ptr(),
                    argv: self.argv_ptrs.as_ptr(),
                }
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_open(store_base: *const c_char) -> *mut BmChanges {
    let Some(store) = opt_path(store_base) else {
        return std::ptr::null_mut();
    };
    let boxed = Box::new(BmChanges {
        inbox: AgentsPanel::new(PathBuf::from(store)),
        title_buf: CString::default(),
        span_texts: Vec::new(),
        spans: Vec::new(),
        notice_buf: CString::default(),
        cwd_buf: CString::default(),
        name_buf: CString::default(),
        argv_strs: Vec::new(),
        argv_ptrs: Vec::new(),
    });
    Box::into_raw(boxed)
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_close(changes: *mut BmChanges) {
    if !changes.is_null() {
        drop(Box::from_raw(changes));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_watch_fd(changes: *const BmChanges) -> c_int {
    if changes.is_null() {
        -1
    } else {
        (*changes).inbox.watch_fd()
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_on_watch_ready(changes: *mut BmChanges) -> bool {
    if changes.is_null() {
        false
    } else {
        (*changes).inbox.on_watch_ready()
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_bar(changes: *const BmChanges) -> BmChangesBar {
    if changes.is_null() {
        return BmChangesBar {
            total_agents: 0,
            total_files: 0,
            unread_agents: 0,
            open: false,
        };
    }
    let s = (*changes).inbox.bar_summary();
    BmChangesBar {
        total_agents: s.total_agents,
        total_files: s.total_files,
        unread_agents: s.unread_agents,
        open: s.open,
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_toggle(
    changes: *mut BmChanges,
    active_broker: *const c_char,
) {
    if changes.is_null() {
        return;
    }
    let broker = if active_broker.is_null() {
        None
    } else {
        CStr::from_ptr(active_broker)
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
    };
    (*changes).inbox.toggle(broker, false);
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_toggle_tab(
    changes: *mut BmChanges,
    active_broker: *const c_char,
    open_agents: c_int,
) {
    if changes.is_null() {
        return;
    }
    let broker = if active_broker.is_null() {
        None
    } else {
        CStr::from_ptr(active_broker)
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
    };
    (*changes).inbox.toggle(broker, open_agents != 0);
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_hide(changes: *mut BmChanges) {
    if !changes.is_null() {
        (*changes).inbox.hide();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_key(
    changes: *mut BmChanges,
    key: *const u8,
    len: usize,
    body_rows: c_int,
    home: *const c_char,
) -> BmChangesOutcome {
    if changes.is_null() || key.is_null() || len == 0 {
        return BmChangesOutcome::default();
    }
    let bytes = std::slice::from_raw_parts(key, len);
    let act = (*changes)
        .inbox
        .handle_key(bytes, body_rows.max(1) as usize, opt_path(home));
    (*changes).pack_outcome(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_mouse(
    changes: *mut BmChanges,
    button: c_int,
    body_row: c_int,
    body_col: c_int,
    release: bool,
    body_rows: c_int,
    home: *const c_char,
) -> BmChangesOutcome {
    if changes.is_null() || body_row < 0 || body_col < 0 {
        return BmChangesOutcome::default();
    }
    let act = (*changes).inbox.handle_mouse(
        button,
        body_row as usize,
        body_col as usize,
        release,
        body_rows.max(1) as usize,
        opt_path(home),
    );
    (*changes).pack_outcome(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_changes_render(
    changes: *mut BmChanges,
    body_rows: c_int,
    body_cols: c_int,
) -> BmChangesFrame {
    if changes.is_null() {
        return BmChangesFrame {
            title: std::ptr::null(),
            spans: std::ptr::null(),
            span_count: 0,
        };
    }
    let me = &mut *changes;
    let rendered = me
        .inbox
        .render(body_rows.max(1) as usize, body_cols.max(1) as usize);
    me.title_buf = cstring_lossy(&rendered.title);
    me.span_texts.clear();
    me.spans.clear();

    let total_spans: usize = rendered.rows.iter().map(Vec::len).sum();
    me.span_texts.reserve(total_spans);
    me.spans.reserve(total_spans);

    for (r_idx, row) in rendered.rows.into_iter().enumerate() {
        let Ok(row_u16) = u16::try_from(r_idx) else {
            break;
        };
        for span in row {
            let len = span.text.len();
            let cstr = cstring_lossy(&span.text);
            let ptr = cstr.as_ptr();
            me.span_texts.push(cstr);
            me.spans.push(BmChangesSpan {
                text: ptr,
                len,
                role: span.role as u8,
                row: row_u16,
            });
        }
    }

    BmChangesFrame {
        title: me.title_buf.as_ptr(),
        spans: me.spans.as_ptr(),
        span_count: me.spans.len(),
    }
}
