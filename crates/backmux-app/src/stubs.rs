//! Zero-overhead C-ABI stubs when optional `backmux-app` features are disabled.
#![allow(dead_code)]

#[cfg(not(feature = "ai"))]
mod ai_stubs {
    use libc::{c_char, c_int};
    use std::ptr;

    #[repr(C)]
    pub struct BmTodoBar {
        pub attention_count: usize,
        pub proposal_count: usize,
        pub active_count: usize,
        pub supervisor_active: bool,
        pub open: bool,
    }
    #[repr(C)]
    pub struct BmTodoFrame {
        pub title: *const c_char,
        pub title_right: *const c_char,
        pub spans: *const std::ffi::c_void,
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

    #[no_mangle]
    pub extern "C" fn bm_todo_open(_: *const c_char, _: *const c_char) -> *mut std::ffi::c_void { ptr::null_mut() }
    #[no_mangle]
    pub extern "C" fn bm_todo_close(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_todo_poll_fds(_: *const std::ffi::c_void, _: *mut libc::pollfd, _: usize) -> usize { 0 }
    #[no_mangle]
    pub extern "C" fn bm_todo_on_ready(_: *mut std::ffi::c_void, _: i64) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_todo_due_ms(_: *const std::ffi::c_void) -> i64 { -1 }
    #[no_mangle]
    pub extern "C" fn bm_todo_bar(_: *const std::ffi::c_void) -> BmTodoBar {
        BmTodoBar { attention_count: 0, proposal_count: 0, active_count: 0, supervisor_active: false, open: false }
    }
    #[no_mangle]
    pub extern "C" fn bm_todo_take_notice(_: *mut std::ffi::c_void, _: *mut c_char, _: usize) -> usize { 0 }
    #[no_mangle]
    pub extern "C" fn bm_todo_is_compact(_: *const std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_todo_is_expanded(_: *const std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_todo_set_compact(_: *mut std::ffi::c_void, _: bool) {}
    #[no_mangle]
    pub extern "C" fn bm_todo_set_expanded(_: *mut std::ffi::c_void, _: bool) {}
    #[no_mangle]
    pub extern "C" fn bm_todo_toggle(_: *mut std::ffi::c_void, _: *const c_char, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_todo_open_review(_: *mut std::ffi::c_void, _: *const c_char, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_todo_hide(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_todo_key(_: *mut std::ffi::c_void, _: *const u8, _: usize, _: c_int, _: *const c_char) -> BmTodoOutcome {
        BmTodoOutcome { kind: 0, geom_op: 0, dx: 0, dy: 0, dw: 0, dh: 0, notice: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_todo_mouse(_: *mut std::ffi::c_void, _: c_int, _: c_int, _: c_int, _: bool, _: c_int, _: *const c_char) -> BmTodoOutcome {
        BmTodoOutcome { kind: 0, geom_op: 0, dx: 0, dy: 0, dw: 0, dh: 0, notice: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_todo_render(_: *mut std::ffi::c_void, _: c_int, _: c_int) -> BmTodoFrame {
        BmTodoFrame { title: c"".as_ptr(), title_right: c"".as_ptr(), spans: ptr::null(), span_count: 0, cursor_row: 0, cursor_col: 0, cursor_visible: false }
    }

    #[repr(C)]
    pub struct BmChangesBar {
        pub total_agents: usize,
        pub total_files: usize,
        pub unread_agents: usize,
        pub open: bool,
    }
    #[repr(C)]
    pub struct BmChangesFrame {
        pub title: *const c_char,
        pub spans: *const std::ffi::c_void,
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

    #[no_mangle]
    pub extern "C" fn bm_changes_open(_: *const c_char) -> *mut std::ffi::c_void { ptr::null_mut() }
    #[no_mangle]
    pub extern "C" fn bm_changes_close(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_changes_watch_fd(_: *const std::ffi::c_void) -> c_int { -1 }
    #[no_mangle]
    pub extern "C" fn bm_changes_on_watch_ready(_: *mut std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_changes_bar(_: *const std::ffi::c_void) -> BmChangesBar {
        BmChangesBar { total_agents: 0, total_files: 0, unread_agents: 0, open: false }
    }
    #[no_mangle]
    pub extern "C" fn bm_changes_toggle(_: *mut std::ffi::c_void, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_changes_toggle_tab(_: *mut std::ffi::c_void, _: *const c_char, _: c_int) {}
    #[no_mangle]
    pub extern "C" fn bm_changes_hide(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_changes_key(_: *mut std::ffi::c_void, _: *const u8, _: usize, _: c_int, _: *const c_char) -> BmChangesOutcome {
        BmChangesOutcome { kind: 0, notice: ptr::null(), cwd: ptr::null(), name: ptr::null(), argv: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_changes_mouse(_: *mut std::ffi::c_void, _: c_int, _: c_int, _: c_int, _: bool, _: c_int, _: *const c_char) -> BmChangesOutcome {
        BmChangesOutcome { kind: 0, notice: ptr::null(), cwd: ptr::null(), name: ptr::null(), argv: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_changes_render(_: *mut std::ffi::c_void, _: c_int, _: c_int) -> BmChangesFrame {
        BmChangesFrame { title: c"".as_ptr(), spans: ptr::null(), span_count: 0 }
    }

    #[repr(C)]
    pub struct BmLauncherFrame {
        pub title: *const c_char,
        pub title_right: *const c_char,
        pub spans: *const std::ffi::c_void,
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

    #[no_mangle]
    pub extern "C" fn bm_launcher_open(_: *const c_char, _: *const c_char) -> *mut std::ffi::c_void { ptr::null_mut() }
    #[no_mangle]
    pub extern "C" fn bm_launcher_close(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_launcher_is_open(_: *const std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_launcher_toggle(_: *mut std::ffi::c_void, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_launcher_show(_: *mut std::ffi::c_void, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_launcher_hide(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_launcher_key(_: *mut std::ffi::c_void, _: *const u8, _: usize) -> BmLauncherOutcome {
        BmLauncherOutcome { kind: 0, notice: ptr::null(), proc_id: ptr::null(), name: ptr::null(), machine: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_launcher_mouse(_: *mut std::ffi::c_void, _: u8, _: i16, _: i16, _: bool) -> BmLauncherOutcome {
        BmLauncherOutcome { kind: 0, notice: ptr::null(), proc_id: ptr::null(), name: ptr::null(), machine: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_launcher_render(_: *mut std::ffi::c_void, _: u16, _: u16) -> BmLauncherFrame {
        BmLauncherFrame { title: c"".as_ptr(), title_right: c"".as_ptr(), spans: ptr::null(), span_count: 0 }
    }
}

#[cfg(not(feature = "web"))]
mod web_stubs {
    use libc::{c_char, c_int};
    use std::ptr;

    #[repr(C)]
    pub struct BmWebFrame {
        pub title: *const c_char,
        pub title_right: *const c_char,
        pub spans: *const std::ffi::c_void,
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

    #[no_mangle]
    pub extern "C" fn bm_web_open(_: *const c_char, _: *const c_char) -> *mut std::ffi::c_void { ptr::null_mut() }
    #[no_mangle]
    pub extern "C" fn bm_web_close(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_web_watch_fd(_: *const std::ffi::c_void) -> c_int { -1 }
    #[no_mangle]
    pub extern "C" fn bm_web_on_ready(_: *mut std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_web_is_open(_: *const std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_web_is_running(_: *const std::ffi::c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_web_toggle(_: *mut std::ffi::c_void, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_web_show(_: *mut std::ffi::c_void, _: *const c_char) {}
    #[no_mangle]
    pub extern "C" fn bm_web_hide(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_web_key(_: *mut std::ffi::c_void, _: *const u8, _: usize) -> BmWebOutcome {
        BmWebOutcome { kind: 0, notice: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_web_mouse(_: *mut std::ffi::c_void, _: u8, _: i16, _: i16, _: bool) -> BmWebOutcome {
        BmWebOutcome { kind: 0, notice: ptr::null() }
    }
    #[no_mangle]
    pub extern "C" fn bm_web_help_card(web: *mut std::ffi::c_void, rows: u16, cols: u16) -> BmWebFrame {
        bm_web_render(web, rows, cols)
    }
    #[no_mangle]
    pub extern "C" fn bm_web_close_help_card(_: *mut std::ffi::c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_web_render(_: *mut std::ffi::c_void, _: u16, _: u16) -> BmWebFrame {
        BmWebFrame { title: c"".as_ptr(), title_right: c"".as_ptr(), spans: ptr::null(), span_count: 0, cursor_row: 0, cursor_col: 0, cursor_visible: false }
    }
}

#[cfg(not(feature = "fx"))]
mod fx_stubs {
    use std::ffi::c_void;
    use std::ptr;

    #[no_mangle]
    pub extern "C" fn bm_watermarks_new() -> *mut c_void { ptr::null_mut() }
    #[no_mangle]
    pub extern "C" fn bm_watermarks_free(_: *mut c_void) {}
    #[no_mangle]
    pub extern "C" fn bm_watermarks_fd(_: *const c_void) -> i32 { -1 }
    #[no_mangle]
    pub extern "C" fn bm_watermarks_ready(_: *mut c_void) -> bool { false }
    #[no_mangle]
    pub extern "C" fn bm_watermarks_draw(
        _: *mut c_void,
        _: *mut c_void,
        _: i32,
        _: i32,
        _: *const c_void,
        _: usize,
        _: *const c_void,
        _: *const bool,
        _: *mut c_void,
    ) {}
}
