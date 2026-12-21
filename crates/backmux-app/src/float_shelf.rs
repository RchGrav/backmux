//! Shelf (N) popup FFI, pointer/focus FFI dispatch, and unit tests for `BmFloatMgr`.
use crate::float_mgr::{BmFloatMgr, FloatEvent, FloatPart, FLOAT_LABELS};
use libc::{c_char, c_int};
use std::ffi::CStr;
use std::slice;

#[no_mangle]
pub unsafe extern "C" fn bm_float_is_open(mgr: *const BmFloatMgr, id: c_int) -> bool {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .is_some_and(|w| w.open && !w.shelved)
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_is_shelved(mgr: *const BmFloatMgr, id: c_int) -> bool {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .is_some_and(|w| w.open && w.shelved)
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_is_pinned(mgr: *const BmFloatMgr, id: c_int) -> bool {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .is_some_and(|w| w.pinned)
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_toggle_pin(mgr: *mut BmFloatMgr, id: c_int) -> bool {
    let Some(w) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) else {
        return false;
    };
    w.pinned = !w.pinned;
    if w.pinned {
        w.dodged = false;
        w.moving = false;
        w.obstructed_pane.clear();
    }
    w.pinned
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_set_pinned(mgr: *mut BmFloatMgr, id: c_int, pinned: bool) {
    if let Some(w) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        w.pinned = pinned;
        if pinned {
            w.dodged = false;
            w.moving = false;
            w.obstructed_pane.clear();
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelve(mgr: *mut BmFloatMgr, id: c_int) {
    if let Some(w) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        if w.open {
            w.shelved = true;
            w.auto_shelved = false;
            w.dodged = false;
            w.moving = false;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_unshelve(mgr: *mut BmFloatMgr, id: c_int, now_ms: i64) {
    if let Some(w) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        if w.open && w.shelved {
            w.shelved = false;
            w.auto_shelved = false;
            w.dodged = false;
            w.obstructed_pane.clear();
            w.x = w.ux;
            w.y = w.uy;
            w.move_start_ms = now_ms;
            w.moving = false;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelf_count(mgr: *const BmFloatMgr) -> usize {
    mgr.as_ref().map_or(0, |m| m.shelf_ids().len())
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelf_id_at(mgr: *const BmFloatMgr, index: usize) -> c_int {
    mgr.as_ref()
        .and_then(|m| m.shelf_ids().get(index).copied())
        .map_or(-1, |i| i as c_int)
}

#[no_mangle]
pub extern "C" fn bm_float_shelf_label(id: c_int) -> *const c_char {
    FLOAT_LABELS.get(id as usize).unwrap_or(&c"Window").as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_part_at(mgr: *const BmFloatMgr, id: c_int, row: c_int, col: c_int) -> c_int {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .map_or(FloatPart::None as c_int, |w| w.part_at(row, col) as c_int)
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_pointer(
    mgr: *mut BmFloatMgr,
    id: c_int,
    b: c_int,
    row: c_int,
    col: c_int,
    release: bool,
    rows: c_int,
    cols: c_int,
) -> c_int {
    mgr.as_mut()
        .and_then(|m| m.wins.get_mut(id as usize))
        .map_or(FloatEvent::None as c_int, |w| w.pointer(b, row, col, release, rows, cols) as c_int)
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn bm_float_on_pane_focus(
    mgr: *mut BmFloatMgr,
    pane_id: *const c_char,
    pane_row: c_int,
    pane_col: c_int,
    pane_rows: c_int,
    pane_cols: c_int,
    arows: c_int,
    tcols: c_int,
    now_ms: i64,
    active_float: u8,
) -> bool {
    let Some(m) = mgr.as_mut() else {
        return false;
    };
    let pid = if pane_id.is_null() {
        ""
    } else {
        CStr::from_ptr(pane_id).to_str().unwrap_or("")
    };
    m.on_pane_focus(
        pid,
        (pane_col, pane_row, pane_cols, pane_rows),
        arows,
        tcols,
        now_ms,
        active_float,
    )
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_open(mgr: *mut BmFloatMgr, anchor_x: c_int) {
    if let Some(m) = mgr.as_mut() {
        m.shelf_open = true;
        m.shelf_anchor_x = anchor_x;
        m.shelf_sel = 0;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_close(mgr: *mut BmFloatMgr) {
    if let Some(m) = mgr.as_mut() {
        m.shelf_open = false;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_is_open(mgr: *const BmFloatMgr) -> bool {
    mgr.as_ref().is_some_and(|m| m.shelf_open && !m.shelf_ids().is_empty())
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_selected(mgr: *const BmFloatMgr) -> usize {
    mgr.as_ref().map_or(0, |m| m.shelf_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_set_selected(mgr: *mut BmFloatMgr, sel: usize) {
    if let Some(m) = mgr.as_mut() {
        let len = m.shelf_ids().len();
        if sel < len {
            m.shelf_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_place(
    mgr: *const BmFloatMgr,
    arows: c_int,
    tcols: c_int,
    y: *mut c_int,
    x: *mut c_int,
    h: *mut c_int,
    w: *mut c_int,
) {
    let Some(m) = mgr.as_ref() else {
        return;
    };
    let count = m.shelf_ids().len().max(1) as c_int;
    let pw = 24.min(tcols.max(1));
    let ph = (count + 2).min(arows.max(1));
    let py = (arows - ph).max(0);
    let px = m.shelf_anchor_x.min((tcols - pw).max(0)).max(0);
    if !y.is_null() { *y = py; }
    if !x.is_null() { *x = px; }
    if !h.is_null() { *h = ph; }
    if !w.is_null() { *w = pw; }
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_key(
    mgr: *mut BmFloatMgr,
    key: *const u8,
    len: usize,
    out_pin: *mut bool,
    out_close: *mut bool,
) -> c_int {
    let Some(m) = mgr.as_mut() else {
        return -1;
    };
    if !out_pin.is_null() { *out_pin = false; }
    if !out_close.is_null() { *out_close = false; }
    let bytes = if len == 0 || key.is_null() { &[] } else { slice::from_raw_parts(key, len) };
    let ids = m.shelf_ids();
    if ids.is_empty() {
        m.shelf_open = false;
        if !out_close.is_null() { *out_close = true; }
        return -1;
    }
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" {
        m.shelf_sel = (m.shelf_sel + ids.len() - 1) % ids.len();
        return -1;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" {
        m.shelf_sel = (m.shelf_sel + 1) % ids.len();
        return -1;
    }
    if bytes == b"\r" || bytes == b"\n" || bytes == b"p" || bytes == b"P" {
        let id = ids[m.shelf_sel.min(ids.len() - 1)] as c_int;
        if !out_pin.is_null() { *out_pin = bytes == b"p" || bytes == b"P"; }
        if !out_close.is_null() { *out_close = true; }
        m.shelf_open = false;
        return id;
    }
    m.shelf_open = false;
    if !out_close.is_null() { *out_close = true; }
    -1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpinned_dodges_in_multi_pane_and_restores_on_leave() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[1].open_at(0, 0, 30, 12, 0, 0);
        // Focus left pane (0..40 of 100x30): clear spot exists at right edge.
        assert!(mgr.on_pane_focus("p1", (0, 0, 40, 30), 30, 100, 1000, 0xFF));
        assert!(mgr.wins[1].dodged);
        assert!(!mgr.wins[1].shelved);
        assert!(mgr.wins[1].ax >= 40);
        // Leaving p1 for p2 (clear of saved (0,0,30,12)) restores automatically.
        assert!(mgr.on_pane_focus("p2", (50, 0, 50, 30), 30, 100, 2000, 0xFF));
        assert!(!mgr.wins[1].dodged);
    }

    #[test]
    fn unpinned_auto_shelves_when_no_clear_space_and_pinned_stays_locked() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[4].open_at(10, 4, 50, 16, 44, 11); // Todo
        mgr.wins[1].open_at(1, 1, 30, 12, 0, 0);    // Window Panel
        mgr.wins[1].pinned = true;

        // Full-screen active pane leaves zero clear space.
        assert!(mgr.on_pane_focus("p1", (0, 0, 80, 24), 24, 80, 1000, 0xFF));
        assert!(mgr.wins[4].shelved && mgr.wins[4].auto_shelved);
        assert_eq!(mgr.shelf_ids(), vec![4]);
        // Pinned Window Panel stayed locked in place.
        assert!(!mgr.wins[1].shelved && !mgr.wins[1].dodged);
        assert_eq!((mgr.wins[1].ux, mgr.wins[1].uy), (1, 1));
        // Saved rectangle of shelved Todo is preserved.
        assert_eq!((mgr.wins[4].ux, mgr.wins[4].uy, mgr.wins[4].uw, mgr.wins[4].uh), (10, 4, 50, 16));
        // Switching to a non-overlapping pane restores auto-shelved Todo.
        assert!(mgr.on_pane_focus("p2", (60, 20, 20, 4), 24, 80, 2000, 0xFF));
        assert!(!mgr.wins[4].shelved);
    }

    #[test]
    fn active_unpinned_floater_is_not_dodged_or_shelved() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[1].open_at(1, 1, 49, 14, 0, 0); // Window Panel, unpinned
        // While Window Panel holds keyboard/menu focus, full-screen zoom does not shelve it.
        assert!(!mgr.on_pane_focus("p1", (0, 0, 80, 24), 24, 80, 1000, 1));
        assert!(mgr.wins[1].open && !mgr.wins[1].shelved && !mgr.wins[1].dodged);
        // Once focus returns to the terminal pane (active_float == BM_FLOAT_NONE), it auto-shelves.
        assert!(mgr.on_pane_focus("p1", (0, 0, 80, 24), 24, 80, 2000, 0xFF));
        assert!(mgr.wins[1].shelved && mgr.wins[1].auto_shelved);
    }

    #[test]
    fn manual_shelve_stays_shelved_across_focus_changes() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[0].open_at(20, 2, 40, 14, 28, 6);
        mgr.wins[0].shelved = true;
        mgr.wins[0].auto_shelved = false;
        assert!(!mgr.on_pane_focus("p1", (0, 0, 10, 10), 30, 100, 1000, 0xFF));
        assert!(mgr.wins[0].shelved);
    }
}
