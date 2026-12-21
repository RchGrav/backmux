//! Unified `' ☰ '` Menu and Button Manager dialog models backed by `BmBar`.
use crate::bar::{btn_label_cstr, BmBar, BTN_COUNT};
use libc::{c_char, c_int};
use std::ffi::CStr;
use std::slice;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    None = 0,
    Chat = 1,
    Records = 2,
    ZoomBar = 3,
    Buttons = 4,
    Todo = 5,
    Agents = 6,
    Effects = 7,
    Vault = 8,
    Server = 9,
    Help = 10,
    Launcher = 11,
}

const MENU_ITEMS: [(&CStr, MenuAction, u8); 11] = [
    (c"Chat", MenuAction::Chat, b'c'),
    (c"Records", MenuAction::Records, b'r'),
    (c"View / Zoom", MenuAction::ZoomBar, b'z'),
    (c"Buttons...", MenuAction::Buttons, b'b'),
    (c"Todo", MenuAction::Todo, b'o'),
    (c"Agents", MenuAction::Agents, b'a'),
    (c"Launch Agent", MenuAction::Launcher, b'/'),
    (c"Effects", MenuAction::Effects, b'e'),
    (c"Vault", MenuAction::Vault, b'v'),
    (c"Server", MenuAction::Server, b's'),
    (c"Help", MenuAction::Help, b'?'),
];

#[no_mangle]
pub unsafe extern "C" fn bm_menu_open(bar: *mut BmBar, anchor_x: c_int) {
    if let Some(b) = bar.as_mut() {
        b.menu_open = true;
        b.menu_anchor_x = anchor_x.max(0);
        b.menu_sel = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_close(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.menu_open = false;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_is_open(bar: *const BmBar) -> bool {
    bar.as_ref().is_some_and(|b| b.menu_open)
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_count(bar: *const BmBar) -> usize {
    if bar.is_null() { 0 } else { MENU_ITEMS.len() }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_label(bar: *const BmBar, index: usize) -> *const c_char {
    if bar.is_null() {
        return c"".as_ptr();
    }
    MENU_ITEMS.get(index).map_or(c"".as_ptr(), |it| it.0.as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_action(bar: *const BmBar, index: usize) -> c_int {
    if bar.is_null() {
        return MenuAction::None as c_int;
    }
    MENU_ITEMS.get(index).map_or(MenuAction::None as c_int, |it| it.1 as c_int)
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_selected(bar: *const BmBar) -> usize {
    bar.as_ref().map_or(0, |b| b.menu_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_set_selected(bar: *mut BmBar, sel: usize) {
    if let Some(b) = bar.as_mut() {
        if sel < MENU_ITEMS.len() {
            b.menu_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_place(
    bar: *const BmBar,
    arows: c_int,
    tcols: c_int,
    y: *mut c_int,
    x: *mut c_int,
    h: *mut c_int,
    w: *mut c_int,
) {
    let Some(b) = bar.as_ref() else {
        return;
    };
    let mw = 18.min(tcols.max(1));
    let mh = (MENU_ITEMS.len() as c_int + 2).min(arows.max(1));
    let my = (arows - mh).max(0);
    let mx = b.menu_anchor_x.min((tcols - mw).max(0)).max(0);
    if !y.is_null() { *y = my; }
    if !x.is_null() { *x = mx; }
    if !h.is_null() { *h = mh; }
    if !w.is_null() { *w = mw; }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_key(
    bar: *mut BmBar,
    key: *const u8,
    len: usize,
    out_close: *mut bool,
) -> c_int {
    let Some(b) = bar.as_mut() else {
        return MenuAction::None as c_int;
    };
    if !out_close.is_null() { *out_close = false; }
    let bytes = if len == 0 || key.is_null() { &[] } else { slice::from_raw_parts(key, len) };
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" {
        b.menu_sel = (b.menu_sel + MENU_ITEMS.len() - 1) % MENU_ITEMS.len();
        return MenuAction::None as c_int;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" {
        b.menu_sel = (b.menu_sel + 1) % MENU_ITEMS.len();
        return MenuAction::None as c_int;
    }
    if bytes == b"\r" || bytes == b"\n" {
        b.menu_open = false;
        if !out_close.is_null() { *out_close = true; }
        return MENU_ITEMS[b.menu_sel.min(MENU_ITEMS.len() - 1)].1 as c_int;
    }
    if bytes.len() == 1 {
        let lower = bytes[0].to_ascii_lowercase();
        if let Some(it) = MENU_ITEMS.iter().find(|it| it.2 == lower) {
            b.menu_open = false;
            if !out_close.is_null() { *out_close = true; }
            return it.1 as c_int;
        }
    }
    b.menu_open = false;
    if !out_close.is_null() { *out_close = true; }
    MenuAction::None as c_int
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_open(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.btns_open = true;
        b.btns_sel = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_close(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.btns_open = false;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_is_open(bar: *const BmBar) -> bool {
    bar.as_ref().is_some_and(|b| b.btns_open)
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_selected(bar: *const BmBar) -> usize {
    bar.as_ref().map_or(0, |b| b.btns_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_set_selected(bar: *mut BmBar, sel: usize) {
    if let Some(b) = bar.as_mut() {
        if sel < BTN_COUNT {
            b.btns_sel = sel;
        }
    }
}

#[no_mangle]
pub extern "C" fn bm_btns_label(btn_id: c_int) -> *const c_char {
    btn_label_cstr(btn_id)
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_key(
    bar: *mut BmBar,
    key: *const u8,
    len: usize,
    out_close: *mut bool,
) -> bool {
    let Some(b) = bar.as_mut() else {
        return false;
    };
    if !out_close.is_null() { *out_close = false; }
    let bytes = if len == 0 || key.is_null() { &[] } else { slice::from_raw_parts(key, len) };
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" {
        b.btns_sel = (b.btns_sel + BTN_COUNT - 1) % BTN_COUNT;
        return false;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" {
        b.btns_sel = (b.btns_sel + 1) % BTN_COUNT;
        return false;
    }
    if bytes == b" " || bytes == b"\r" || bytes == b"\n" {
        b.toggle(b.btns_sel);
        return true;
    }
    if bytes == b"\x1b[C"
        || bytes == b"\x1b[D"
        || bytes == b"\x1bOC"
        || bytes == b"\x1bOD"
        || bytes == b"s"
        || bytes == b"S"
    {
        b.switch_side(b.btns_sel);
        return true;
    }
    if bytes == b"r" || bytes == b"R" {
        b.reset();
        return true;
    }
    b.btns_open = false;
    if !out_close.is_null() { *out_close = true; }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::{bm_bar_close, bm_bar_open};

    #[test]
    fn menu_contains_core_and_hidden_items() {
        let bar = bm_bar_open();
        unsafe {
            assert!(!bar.is_null());
            bm_menu_open(bar, 1);
            let mut close = false;
            assert_eq!(bm_menu_key(bar, b"b".as_ptr(), 1, &mut close), MenuAction::Buttons as c_int);
            assert!(close);
            bm_menu_open(bar, 1);
            assert_eq!(bm_menu_key(bar, b"e".as_ptr(), 1, &mut close), MenuAction::Effects as c_int);
            bm_menu_open(bar, 1);
            assert_eq!(bm_menu_key(bar, b"o".as_ptr(), 1, &mut close), MenuAction::Todo as c_int);
            bm_bar_close(bar);
        }
    }
}
