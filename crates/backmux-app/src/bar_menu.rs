//! Unified `' ☰ '` Menu and Button Manager dialog models backed by `BmBar`.
use crate::bar::{btn_enabled, btn_label_cstr, BmBar, BTN_COUNT, BTN_NONE, F_BTNS_OPEN, F_MENU_OPEN};
use crate::features::{compiled_features, BM_FEAT_AI, BM_FEAT_FX, BM_FEAT_WEB};
use libc::c_char;
use std::ffi::CStr;
use std::slice;

#[repr(u8)]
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
    PrefixKey = 12,
    RecoverLost = 13,
    Export = 14,
    Weather = 15,
}

const _: () = {
    assert!(core::mem::size_of::<MenuAction>() == 1);
};

const MENU_ITEMS: [(&CStr, MenuAction, u8); 15] = [
    (c"Chat", MenuAction::Chat, b'c'),
    (c"Records", MenuAction::Records, b'r'),
    (c"Export...", MenuAction::Export, b'x'),
    (c"Recover Lost...", MenuAction::RecoverLost, b'l'),
    (c"View / Zoom", MenuAction::ZoomBar, b'z'),
    (c"Buttons...", MenuAction::Buttons, b'b'),
    (c"Prefix Key...", MenuAction::PrefixKey, b'p'),
    (c"Todo", MenuAction::Todo, b'o'),
    (c"Agents", MenuAction::Agents, b'a'),
    (c"Launch Agent", MenuAction::Launcher, b'/'),
    (c"Effects", MenuAction::Effects, b'e'),
    (c"Weather", MenuAction::Weather, b'w'),
    (c"Vault", MenuAction::Vault, b'v'),
    (c"Server", MenuAction::Server, b's'),
    (c"Help", MenuAction::Help, b'?'),
];

fn item_enabled(act: MenuAction) -> bool {
    let f = compiled_features();
    match act {
        MenuAction::Todo | MenuAction::Agents | MenuAction::Launcher => (f & BM_FEAT_AI) != 0,
        MenuAction::Effects | MenuAction::Weather => (f & BM_FEAT_FX) != 0,
        MenuAction::Server => (f & BM_FEAT_WEB) != 0,
        _ => true,
    }
}

fn enabled_menu_indices() -> ([usize; MENU_ITEMS.len()], usize) {
    let mut out = [0usize; MENU_ITEMS.len()];
    let mut n = 0usize;
    for (i, it) in MENU_ITEMS.iter().enumerate() {
        if item_enabled(it.1) {
            out[n] = i;
            n += 1;
        }
    }
    (out, n)
}

fn enabled_btn_ids() -> ([u8; BTN_COUNT], usize) {
    let mut out = [BTN_NONE; BTN_COUNT];
    let mut n = 0usize;
    for id in 0..BTN_COUNT as u8 {
        if btn_enabled(id) {
            out[n] = id;
            n += 1;
        }
    }
    (out, n)
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_open(bar: *mut BmBar, anchor_x: i16) {
    if let Some(b) = bar.as_mut() {
        b.set_flag(F_MENU_OPEN, true);
        b.menu_anchor_x = anchor_x.max(0);
        b.menu_sel = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_close(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.set_flag(F_MENU_OPEN, false);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_is_open(bar: *const BmBar) -> bool {
    bar.as_ref().is_some_and(|b| b.has_flag(F_MENU_OPEN))
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_count(bar: *const BmBar) -> u8 {
    if bar.is_null() {
        0
    } else {
        enabled_menu_indices().1 as u8
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_label(bar: *const BmBar, index: u8) -> *const c_char {
    if bar.is_null() {
        return c"".as_ptr();
    }
    let (idx, n) = enabled_menu_indices();
    if (index as usize) >= n {
        return c"".as_ptr();
    }
    MENU_ITEMS[idx[index as usize]].0.as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_action(bar: *const BmBar, index: u8) -> u8 {
    if bar.is_null() {
        return MenuAction::None as u8;
    }
    let (idx, n) = enabled_menu_indices();
    if (index as usize) >= n {
        return MenuAction::None as u8;
    }
    MENU_ITEMS[idx[index as usize]].1 as u8
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_selected(bar: *const BmBar) -> u8 {
    bar.as_ref().map_or(0, |b| b.menu_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_set_selected(bar: *mut BmBar, sel: u8) {
    if let Some(b) = bar.as_mut() {
        let (_, n) = enabled_menu_indices();
        if (sel as usize) < n {
            b.menu_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_place(
    bar: *const BmBar,
    arows: u16,
    tcols: u16,
    y: *mut u16,
    x: *mut u16,
    h: *mut u16,
    w: *mut u16,
) {
    let Some(b) = bar.as_ref() else {
        return;
    };
    let (_, n) = enabled_menu_indices();
    let mw = 21u16.min(tcols.max(1));
    let mh = (n as u16 + 2).min(arows.max(1));
    let my = arows.saturating_sub(mh);
    let max_x = tcols.saturating_sub(mw) as i16;
    let mx = b.menu_anchor_x.min(max_x).max(0) as u16;
    if !y.is_null() {
        *y = my;
    }
    if !x.is_null() {
        *x = mx;
    }
    if !h.is_null() {
        *h = mh;
    }
    if !w.is_null() {
        *w = mw;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_menu_key(
    bar: *mut BmBar,
    key: *const u8,
    len: usize,
    out_close: *mut bool,
) -> u8 {
    let Some(b) = bar.as_mut() else {
        return MenuAction::None as u8;
    };
    if !out_close.is_null() {
        *out_close = false;
    }
    let bytes = if len == 0 || key.is_null() {
        &[]
    } else {
        slice::from_raw_parts(key, len)
    };
    let (idx, n) = enabled_menu_indices();
    if n == 0 {
        b.set_flag(F_MENU_OPEN, false);
        if !out_close.is_null() {
            *out_close = true;
        }
        return MenuAction::None as u8;
    }
    let count = n as u8;
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" {
        b.menu_sel = (b.menu_sel + count - 1) % count;
        return MenuAction::None as u8;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" {
        b.menu_sel = (b.menu_sel + 1) % count;
        return MenuAction::None as u8;
    }
    if bytes == b"\r" || bytes == b"\n" {
        b.set_flag(F_MENU_OPEN, false);
        if !out_close.is_null() {
            *out_close = true;
        }
        let sel = b.menu_sel.min(count - 1) as usize;
        return MENU_ITEMS[idx[sel]].1 as u8;
    }
    if bytes.len() == 1 {
        let lower = bytes[0].to_ascii_lowercase();
        if let Some(&item_i) = idx[..n].iter().find(|&&i| MENU_ITEMS[i].2 == lower) {
            b.set_flag(F_MENU_OPEN, false);
            if !out_close.is_null() {
                *out_close = true;
            }
            return MENU_ITEMS[item_i].1 as u8;
        }
    }
    b.set_flag(F_MENU_OPEN, false);
    if !out_close.is_null() {
        *out_close = true;
    }
    MenuAction::None as u8
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_open(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.set_flag(F_BTNS_OPEN, true);
        b.btns_sel = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_close(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.set_flag(F_BTNS_OPEN, false);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_is_open(bar: *const BmBar) -> bool {
    bar.as_ref().is_some_and(|b| b.has_flag(F_BTNS_OPEN))
}

#[no_mangle]
pub extern "C" fn bm_btns_count() -> u8 {
    enabled_btn_ids().1 as u8
}

#[no_mangle]
pub extern "C" fn bm_btns_id_at(index: u8) -> u8 {
    let (ids, n) = enabled_btn_ids();
    if (index as usize) >= n {
        BTN_NONE
    } else {
        ids[index as usize]
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_selected(bar: *const BmBar) -> u8 {
    bar.as_ref().map_or(0, |b| b.btns_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_btns_set_selected(bar: *mut BmBar, sel: u8) {
    if let Some(b) = bar.as_mut() {
        let (_, n) = enabled_btn_ids();
        if (sel as usize) < n {
            b.btns_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_auto_chat(bar: *const BmBar) -> bool {
    bar.as_ref().is_some_and(|b| b.auto_chat)
}

#[no_mangle]
pub extern "C" fn bm_btns_label(btn_id: u8) -> *const c_char {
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
    if !out_close.is_null() {
        *out_close = false;
    }
    let bytes = if len == 0 || key.is_null() {
        &[]
    } else {
        slice::from_raw_parts(key, len)
    };
    let (ids, n) = enabled_btn_ids();
    if n == 0 {
        b.set_flag(F_BTNS_OPEN, false);
        if !out_close.is_null() {
            *out_close = true;
        }
        return false;
    }
    let count = n as u8;
    let cur_id = ids[(b.btns_sel.min(count - 1)) as usize];
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" {
        b.btns_sel = (b.btns_sel + count - 1) % count;
        return false;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" {
        b.btns_sel = (b.btns_sel + 1) % count;
        return false;
    }
    if bytes == b" " || bytes == b"\r" || bytes == b"\n" {
        b.toggle(cur_id);
        return true;
    }
    if bytes == b"\x1b[C"
        || bytes == b"\x1b[D"
        || bytes == b"\x1bOC"
        || bytes == b"\x1bOD"
        || bytes == b"s"
        || bytes == b"S"
    {
        b.switch_side(cur_id);
        return true;
    }
    if bytes == b"r" || bytes == b"R" {
        b.reset();
        return true;
    }
    b.set_flag(F_BTNS_OPEN, false);
    if !out_close.is_null() {
        *out_close = true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::{bm_bar_close, bm_bar_open};

    #[test]
    fn menu_contains_core_and_enabled_items() {
        let bar = bm_bar_open();
        unsafe {
            assert!(!bar.is_null());
            bm_menu_open(bar, 1);
            let mut close = false;
            assert_eq!(bm_menu_key(bar, b"b".as_ptr(), 1, &mut close), MenuAction::Buttons as u8);
            assert!(close);

            bm_menu_open(bar, 1);
            assert_eq!(bm_menu_key(bar, b"p".as_ptr(), 1, &mut close), MenuAction::PrefixKey as u8);
            assert!(close);

            let expect_fx = if cfg!(feature = "fx") { MenuAction::Effects as u8 } else { MenuAction::None as u8 };
            bm_menu_open(bar, 1);
            assert_eq!(bm_menu_key(bar, b"e".as_ptr(), 1, &mut close), expect_fx);

            let expect_todo = if cfg!(feature = "ai") { MenuAction::Todo as u8 } else { MenuAction::None as u8 };
            bm_menu_open(bar, 1);
            assert_eq!(bm_menu_key(bar, b"o".as_ptr(), 1, &mut close), expect_todo);

            let expect_srv = if cfg!(feature = "web") { MenuAction::Server as u8 } else { MenuAction::None as u8 };
            bm_menu_open(bar, 1);
            assert_eq!(bm_menu_key(bar, b"s".as_ptr(), 1, &mut close), expect_srv);

            // Button manager omits disabled feature buttons too.
            for idx in 0..bm_btns_count() {
                let id = bm_btns_id_at(idx);
                assert!(btn_enabled(id));
            }
            bm_bar_close(bar);
        }
    }
}
