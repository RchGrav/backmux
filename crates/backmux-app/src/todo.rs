//! Application boundary for the floating, movable, resizable Backmux Todo window.
//! Rust owns `TodoPanel`, its `DirWatcher` fds, drafts, and scratch FFI buffers.
use backmux::todo_panel::{TodoAction, TodoGeomOp, TodoPanel};
use libc::{c_char, c_int, pollfd, POLLIN};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};

const BM_TODO_NONE: c_int = 0;
const BM_TODO_REDRAW: c_int = 1;
const BM_TODO_CLOSE: c_int = 2;
const BM_TODO_NOTICE: c_int = 3;
const BM_TODO_GEOM: c_int = 4;
const BM_TODO_OPEN_WEB: c_int = 5;

const BM_TODO_GEOM_NONE: c_int = 0;
const BM_TODO_GEOM_EXPAND_TOGGLE: c_int = 1;
const BM_TODO_GEOM_COMPACT_TOGGLE: c_int = 2;
const BM_TODO_GEOM_NUDGE: c_int = 3;

#[repr(C)]
pub struct BmTodoBar {
    pub attention_count: usize,
    pub proposal_count: usize,
    pub active_count: usize,
    pub supervisor_active: bool,
    pub open: bool,
}

#[repr(C)]
pub struct BmTodoSpan {
    pub text: *const c_char,
    pub len: usize,
    pub role: u8,
    pub row: u16,
}

#[repr(C)]
pub struct BmTodoFrame {
    pub title: *const c_char,
    pub title_right: *const c_char,
    pub spans: *const BmTodoSpan,
    pub span_count: usize,
    pub cursor_row: i16,
    pub cursor_col: i16,
    pub cursor_visible: bool,
}

#[repr(C)]
pub struct BmTodoOutcome {
    pub kind: c_int,
    pub geom_op: c_int,
    pub dx: c_int,
    pub dy: c_int,
    pub dw: c_int,
    pub dh: c_int,
    pub notice: *const c_char,
}

impl Default for BmTodoOutcome {
    fn default() -> Self {
        Self {
            kind: BM_TODO_NONE,
            geom_op: BM_TODO_GEOM_NONE,
            dx: 0,
            dy: 0,
            dw: 0,
            dh: 0,
            notice: std::ptr::null(),
        }
    }
}

pub struct BmTodo {
    panel: TodoPanel,
    title_buf: CString,
    title_right_buf: CString,
    span_texts: Vec<CString>,
    spans: Vec<BmTodoSpan>,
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

unsafe fn opt_str<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    let s = CStr::from_ptr(p).to_str().ok()?;
    (!s.is_empty()).then_some(s)
}

impl BmTodo {
    fn pack_outcome(&mut self, act: TodoAction) -> BmTodoOutcome {
        match act {
            TodoAction::None => BmTodoOutcome::default(),
            TodoAction::Redraw => BmTodoOutcome {
                kind: BM_TODO_REDRAW,
                ..Default::default()
            },
            TodoAction::Close => BmTodoOutcome {
                kind: BM_TODO_CLOSE,
                ..Default::default()
            },
            TodoAction::OpenWeb => BmTodoOutcome {
                kind: BM_TODO_OPEN_WEB,
                ..Default::default()
            },
            TodoAction::Notice(msg) => {
                self.notice_buf = cstring_lossy(&msg);
                BmTodoOutcome {
                    kind: BM_TODO_NOTICE,
                    notice: self.notice_buf.as_ptr(),
                    ..Default::default()
                }
            }
            TodoAction::Geom(op) => match op {
                TodoGeomOp::ExpandToggle => BmTodoOutcome {
                    kind: BM_TODO_GEOM,
                    geom_op: BM_TODO_GEOM_EXPAND_TOGGLE,
                    ..Default::default()
                },
                TodoGeomOp::CompactToggle => BmTodoOutcome {
                    kind: BM_TODO_GEOM,
                    geom_op: BM_TODO_GEOM_COMPACT_TOGGLE,
                    ..Default::default()
                },
                TodoGeomOp::Nudge { dx, dy, dw, dh } => BmTodoOutcome {
                    kind: BM_TODO_GEOM,
                    geom_op: BM_TODO_GEOM_NUDGE,
                    dx,
                    dy,
                    dw,
                    dh,
                    notice: std::ptr::null(),
                },
            },
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_open(
    store_base: *const c_char,
    initial_cwd: *const c_char,
) -> *mut BmTodo {
    let Some(store) = opt_path(store_base) else {
        return std::ptr::null_mut();
    };
    let cwd = opt_path(initial_cwd);
    Box::into_raw(Box::new(BmTodo {
        panel: TodoPanel::new(store, cwd),
        title_buf: CString::default(),
        title_right_buf: CString::default(),
        span_texts: Vec::new(),
        spans: Vec::new(),
        notice_buf: CString::default(),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_close(todo: *mut BmTodo) {
    if !todo.is_null() {
        drop(Box::from_raw(todo));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_poll_fds(
    todo: *const BmTodo,
    fds: *mut pollfd,
    cap: usize,
) -> usize {
    if todo.is_null() || fds.is_null() || cap == 0 {
        return 0;
    }
    let watch = (*todo).panel.watch_fds();
    let count = watch.len().min(cap);
    for (i, &fd) in watch.iter().take(count).enumerate() {
        *fds.add(i) = pollfd {
            fd,
            events: POLLIN,
            revents: 0,
        };
    }
    count
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_on_ready(todo: *mut BmTodo, now_ms: i64) -> bool {
    if todo.is_null() {
        return false;
    }
    (*todo).panel.on_ready(now_ms)
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_due_ms(todo: *const BmTodo) -> i64 {
    if todo.is_null() {
        return -1;
    }
    (*todo).panel.due_ms()
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_bar(todo: *const BmTodo) -> BmTodoBar {
    if todo.is_null() {
        return BmTodoBar {
            attention_count: 0,
            proposal_count: 0,
            active_count: 0,
            supervisor_active: false,
            open: false,
        };
    }
    let s = (*todo).panel.bar_summary();
    BmTodoBar {
        attention_count: s.attention_count,
        proposal_count: s.proposal_count,
        active_count: s.active_count,
        supervisor_active: s.supervisor_active,
        open: s.open,
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_take_notice(
    todo: *mut BmTodo,
    out: *mut c_char,
    cap: usize,
) -> usize {
    if todo.is_null() || out.is_null() || cap == 0 {
        return 0;
    }
    let Some(msg) = (*todo).panel.take_notice() else {
        return 0;
    };
    let clean = msg.replace('\0', " ");
    let bytes = clean.as_bytes();
    let n = bytes.len().min(cap - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), out as *mut u8, n);
    *out.add(n) = 0;
    n
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_is_compact(todo: *const BmTodo) -> bool {
    !todo.is_null() && (*todo).panel.is_compact()
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_is_expanded(todo: *const BmTodo) -> bool {
    !todo.is_null() && (*todo).panel.is_expanded()
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_set_compact(todo: *mut BmTodo, compact: bool) {
    if !todo.is_null() {
        (*todo).panel.set_compact(compact);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_set_expanded(todo: *mut BmTodo, expanded: bool) {
    if !todo.is_null() {
        (*todo).panel.set_expanded(expanded);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_toggle(
    todo: *mut BmTodo,
    active_cwd: *const c_char,
    active_broker: *const c_char,
) {
    if todo.is_null() {
        return;
    }
    let cwd = opt_path(active_cwd);
    let broker = opt_str(active_broker);
    (*todo).panel.toggle(cwd.as_deref(), broker);
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_open_review(
    todo: *mut BmTodo,
    active_cwd: *const c_char,
    active_broker: *const c_char,
) {
    if todo.is_null() {
        return;
    }
    let cwd = opt_path(active_cwd);
    let broker = opt_str(active_broker);
    (*todo).panel.open_review(cwd.as_deref(), broker);
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_hide(todo: *mut BmTodo) {
    if !todo.is_null() {
        (*todo).panel.hide();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_key(
    todo: *mut BmTodo,
    key: *const u8,
    len: usize,
    body_rows: c_int,
    body_cols: c_int,
    home: *const c_char,
) -> BmTodoOutcome {
    if todo.is_null() || key.is_null() || len == 0 {
        return BmTodoOutcome::default();
    }
    let bytes = std::slice::from_raw_parts(key, len);
    let home_path = opt_str(home).map(Path::new);
    let act = (*todo).panel.handle_key(
        bytes,
        body_rows.max(1) as usize,
        body_cols.max(1) as usize,
        home_path,
    );
    (*todo).pack_outcome(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_mouse(
    todo: *mut BmTodo,
    button: c_int,
    body_row: c_int,
    body_col: c_int,
    release: bool,
    body_rows: c_int,
    body_cols: c_int,
) -> BmTodoOutcome {
    if todo.is_null() || body_row < 0 || body_col < 0 {
        return BmTodoOutcome::default();
    }
    let act = (*todo).panel.handle_mouse(
        button,
        body_row as usize,
        body_col as usize,
        release,
        body_rows.max(1) as usize,
        body_cols.max(1) as usize,
    );
    (*todo).pack_outcome(act)
}

#[no_mangle]
pub unsafe extern "C" fn bm_todo_render(
    todo: *mut BmTodo,
    body_rows: c_int,
    body_cols: c_int,
) -> BmTodoFrame {
    if todo.is_null() {
        return BmTodoFrame {
            title: std::ptr::null(),
            title_right: std::ptr::null(),
            spans: std::ptr::null(),
            span_count: 0,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: false,
        };
    }
    let this = &mut *todo;
    let frame = this
        .panel
        .render(body_rows.max(1) as usize, body_cols.max(1) as usize);
    this.title_buf = cstring_lossy(&frame.title);
    this.title_right_buf = cstring_lossy(&frame.title_right);
    this.span_texts.clear();
    this.spans.clear();
    this.span_texts.reserve(frame.spans.len());
    this.spans.reserve(frame.spans.len());
    for sp in frame.spans {
        let cs = cstring_lossy(&sp.text);
        let len = cs.as_bytes().len();
        this.span_texts.push(cs);
        let ptr = this.span_texts.last().unwrap().as_ptr();
        this.spans.push(BmTodoSpan {
            text: ptr,
            len,
            role: sp.role,
            row: sp.row,
        });
    }
    BmTodoFrame {
        title: this.title_buf.as_ptr(),
        title_right: this.title_right_buf.as_ptr(),
        spans: this.spans.as_ptr(),
        span_count: this.spans.len(),
        cursor_row: frame.cursor_row,
        cursor_col: frame.cursor_col,
        cursor_visible: frame.cursor_visible,
    }
}
