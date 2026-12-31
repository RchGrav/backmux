//! Non-destructive, viewport-preserving pane zoom/peek state, centered
//! `"Add to bar"` quick-peek terminal buttons, Window Panel double-click
//! detection, and the Window Panel right-click context menu model.
//! Implemented in Blood (`blood/console/src/zoom_peek.blood` + `blood/cabi/src/zoom_peek_abi.blood`).
#![allow(dead_code)]

use crate::blood_abi;
use libc::c_char;
use std::cell::RefCell;

pub const PM_F_HAS_RECORD: u8 = 1 << 0;
pub const PM_F_IS_REMOTE: u8 = 1 << 1;
pub const PM_F_IS_ZOOMED: u8 = 1 << 2;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAct {
    None = 0,
    Zoom = 1,
    BarToggle = 2,
    NewTerm = 3,
    Attach = 4,
    Info = 5,
    Edit = 6,
    Save = 7,
    Detach = 8,
    Kill = 9,
    FitSize = 10,
}

thread_local! {
    static ZOOM_PANE_ID: RefCell<[u8; 256]> = const { RefCell::new([0u8; 256]) };
    static ZOOM_BAR_AT: RefCell<[u8; 256]> = const { RefCell::new([0u8; 256]) };
    static PANE_MENU_TITLE: RefCell<[u8; 256]> = const { RefCell::new([0u8; 256]) };
    static PANE_MENU_TARGET: RefCell<[u8; 256]> = const { RefCell::new([0u8; 256]) };
    static PANE_MENU_LABEL: RefCell<[u8; 256]> = const { RefCell::new([0u8; 256]) };
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_pane_id(h: u64) -> *const c_char {
    ZOOM_PANE_ID.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf[0] = 0;
        let _ = blood_abi::bm_blood_zoom_pane_id_copy(h, buf.as_mut_ptr(), buf.len());
        buf.as_ptr().cast::<c_char>()
    })
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_bar_at(h: u64, index: u8) -> *const c_char {
    ZOOM_BAR_AT.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf[0] = 0;
        let _ = blood_abi::bm_blood_zoom_bar_at_copy(h, index, buf.as_mut_ptr(), buf.len());
        buf.as_ptr().cast::<c_char>()
    })
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_title(h: u64) -> *const c_char {
    PANE_MENU_TITLE.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf[0] = 0;
        let _ = blood_abi::bm_blood_pane_menu_title_copy(h, buf.as_mut_ptr(), buf.len());
        buf.as_ptr().cast::<c_char>()
    })
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_target_id(h: u64) -> *const c_char {
    PANE_MENU_TARGET.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf[0] = 0;
        let _ = blood_abi::bm_blood_pane_menu_target_id_copy(h, buf.as_mut_ptr(), buf.len());
        buf.as_ptr().cast::<c_char>()
    })
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_label(h: u64, index: u8) -> *const c_char {
    PANE_MENU_LABEL.with(|cell| {
        let mut buf = cell.borrow_mut();
        buf[0] = 0;
        let _ = blood_abi::bm_blood_pane_menu_label_copy(h, index, buf.as_mut_ptr(), buf.len());
        buf.as_ptr().cast::<c_char>()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};

    fn cstr(p: *const c_char) -> String {
        unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() }
    }

    fn buf_str(buf: &[c_char]) -> String {
        unsafe { CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned() }
    }

    #[test]
    fn zoom_switch_preserves_original_return_focus_and_cleans_up() {
        unsafe {
            let z = blood_abi::bm_zoom_peek_open();
            let mut restore = [0 as c_char; 64];
            assert_eq!(blood_abi::bm_zoom_toggle(z, c"p2".as_ptr(), c"p1".as_ptr(), true, restore.as_mut_ptr(), 64), 1);
            assert_eq!(cstr(bm_zoom_pane_id(z)), "p2");
            assert_eq!(blood_abi::bm_zoom_toggle(z, c"p3".as_ptr(), c"p2".as_ptr(), true, restore.as_mut_ptr(), 64), 1);
            assert_eq!(blood_abi::bm_zoom_toggle(z, c"p3".as_ptr(), c"p3".as_ptr(), true, restore.as_mut_ptr(), 64), 0);
            assert_eq!(buf_str(&restore), "p1");
            assert!(!blood_abi::bm_zoom_active(z));

            assert_eq!(blood_abi::bm_zoom_toggle(z, c"p1".as_ptr(), c"p1".as_ptr(), false, restore.as_mut_ptr(), 64), -1);

            assert!(blood_abi::bm_zoom_bar_toggle(z, c"p2".as_ptr()));
            assert!(blood_abi::bm_zoom_bar_has(z, c"p2".as_ptr()));
            assert_eq!(blood_abi::bm_zoom_toggle(z, c"p2".as_ptr(), c"p1".as_ptr(), true, restore.as_mut_ptr(), 64), 1);
            assert!(blood_abi::bm_zoom_on_pane_gone(z, c"p2".as_ptr(), restore.as_mut_ptr(), 64));
            assert_eq!(buf_str(&restore), "p1");
            assert!(!blood_abi::bm_zoom_bar_has(z, c"p2".as_ptr()));
            assert!(!blood_abi::bm_zoom_active(z));
            blood_abi::bm_zoom_peek_close(z);
        }
    }

    #[test]
    fn double_click_detector_respects_400ms_window() {
        unsafe {
            let z = blood_abi::bm_zoom_peek_open();
            assert!(!blood_abi::bm_zoom_panel_click(z, c"p1".as_ptr(), 1000));
            assert!(blood_abi::bm_zoom_panel_click(z, c"p1".as_ptr(), 1300));
            assert!(!blood_abi::bm_zoom_panel_click(z, c"p1".as_ptr(), 1350));
            assert!(!blood_abi::bm_zoom_panel_click(z, c"p1".as_ptr(), 1800));
            assert!(!blood_abi::bm_zoom_panel_click(z, c"p2".as_ptr(), 1850));
            blood_abi::bm_zoom_peek_close(z);
        }
    }

    #[test]
    fn menu_handles_empty_partial_and_full_windows() {
        unsafe {
            let z = blood_abi::bm_zoom_peek_open();
            blood_abi::bm_pane_menu_open(z, c"".as_ptr(), c"Window 3".as_ptr(), 0, 8, 5, 10);
            assert_eq!(blood_abi::bm_pane_menu_count(z), 2);
            assert_eq!(blood_abi::bm_pane_menu_action(z, 0), MenuAct::NewTerm as u8);
            assert!(blood_abi::bm_pane_menu_usable(z, 0));
            assert_eq!(blood_abi::bm_pane_menu_action(z, 1), MenuAct::Attach as u8);
            let mut closed = false;
            assert_eq!(blood_abi::bm_pane_menu_key(z, b"n".as_ptr(), 1, &mut closed), MenuAct::NewTerm as u8);
            assert!(closed);

            let pid = CString::new("abc123def456").unwrap();
            blood_abi::bm_pane_menu_open(z, pid.as_ptr(), c"builder".as_ptr(), PM_F_HAS_RECORD, 9, 5, 10);
            let n = blood_abi::bm_pane_menu_count(z);
            assert!((0..n).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::BarToggle as u8 && cstr(bm_pane_menu_label(z, i)) == "Add to bar"));
            assert!((0..n).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::NewTerm as u8));
            assert!((0..n).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::Attach as u8));

            blood_abi::bm_zoom_bar_toggle(z, pid.as_ptr());
            blood_abi::bm_pane_menu_open(
                z,
                pid.as_ptr(),
                c"builder".as_ptr(),
                PM_F_HAS_RECORD | PM_F_IS_REMOTE | PM_F_IS_ZOOMED,
                -1,
                5,
                10,
            );
            let n2 = blood_abi::bm_pane_menu_count(z);
            assert!(!(0..n2).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::NewTerm as u8));
            assert!((0..n2).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::Zoom as u8 && cstr(bm_pane_menu_label(z, i)) == "Zoom off"));
            assert!((0..n2).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::BarToggle as u8 && cstr(bm_pane_menu_label(z, i)) == "Remove from bar"));
            assert!((0..n2).any(|i| blood_abi::bm_pane_menu_action(z, i) == MenuAct::Edit as u8 && !blood_abi::bm_pane_menu_usable(z, i)));
            blood_abi::bm_zoom_peek_close(z);
        }
    }

    #[test]
    fn follow_zoom_keeps_zoom_and_original_return_focus() {
        unsafe {
            let z = blood_abi::bm_zoom_peek_open();
            let mut restore = [0 as c_char; 64];
            blood_abi::bm_zoom_follow(z, c"p2".as_ptr());
            assert!(!blood_abi::bm_zoom_active(z));
            assert_eq!(blood_abi::bm_zoom_toggle(z, c"p2".as_ptr(), c"p1".as_ptr(), true, restore.as_mut_ptr(), 64), 1);
            blood_abi::bm_zoom_follow(z, c"p3".as_ptr());
            assert_eq!(cstr(bm_zoom_pane_id(z)), "p3");
            blood_abi::bm_zoom_follow(z, c"".as_ptr());
            assert_eq!(cstr(bm_zoom_pane_id(z)), "p3");
            assert!(blood_abi::bm_zoom_exit(z, restore.as_mut_ptr(), 64));
            assert_eq!(buf_str(&restore), "p1");
            assert!(!blood_abi::bm_zoom_active(z));
            blood_abi::bm_zoom_peek_close(z);
        }
    }
}
