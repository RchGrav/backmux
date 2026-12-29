//! Shelf (N) popup FFI, pointer/focus FFI dispatch, and unit tests for `BmFloatMgr`.
use crate::float_mgr::{
    BmFloatMgr, FloatEvent, FloatPart, Grab, FLOAT_LABELS, FLOAT_NONE, F_AUTO_SHELVED, F_DODGED,
    F_MOVING, F_OPEN, F_PINNED, F_PLACED, F_SHELVED,
};
use libc::c_char;
use std::ffi::CStr;
use std::slice;

#[no_mangle]
pub extern "C" fn bm_float_mgr_open() -> *mut BmFloatMgr {
    Box::into_raw(Box::new(BmFloatMgr::new()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_mgr_close(mgr: *mut BmFloatMgr) {
    if !mgr.is_null() {
        drop(Box::from_raw(mgr));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_open(
    mgr: *mut BmFloatMgr,
    id: u8,
    x: i16,
    y: i16,
    w: u16,
    h: u16,
    min_w: u16,
    min_h: u16,
) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.open_at(x, y, w, h, min_w, min_h);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_close(mgr: *mut BmFloatMgr, id: u8) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.set(F_OPEN | F_SHELVED | F_AUTO_SHELVED | F_DODGED | F_MOVING, false);
        win.grab = Grab::None;
        win.obstructed_pane.clear();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_set_user_rect(
    mgr: *mut BmFloatMgr,
    id: u8,
    x: i16,
    y: i16,
    w: u16,
    h: u16,
    min_w: u16,
    min_h: u16,
) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.ux = x;
        win.uy = y;
        win.uw = w;
        win.uh = h;
        win.min_w = min_w;
        win.min_h = min_h;
        win.set(F_PLACED, true);
        win.set(F_DODGED | F_MOVING, false);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_fit(
    mgr: *mut BmFloatMgr,
    id: u8,
    w: u16,
    h: u16,
    rows: u16,
    cols: u16,
) {
    if let Some(m) = mgr.as_mut() {
        m.last_rows = rows;
        m.last_cols = cols;
        if let Some(win) = m.wins.get_mut(id as usize) {
            win.fit(w, h, rows, cols);
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_step(
    mgr: *mut BmFloatMgr,
    id: u8,
    now_ms: i64,
    motion_ms: f64,
    x: *mut i16,
    y: *mut i16,
    w: *mut u16,
    h: *mut u16,
) -> bool {
    let Some(m) = mgr.as_mut() else {
        return false;
    };
    let (rows, cols) = (m.last_rows.max(1), m.last_cols.max(1));
    let Some(win) = m.wins.get_mut(id as usize) else {
        return false;
    };
    let (tx, ty, tw, th) = win.target_rect(rows, cols);
    // The last step must also publish the exact destination to the compositor.
    let was_moving = win.has(F_MOVING);
    if win.has(F_MOVING) && motion_ms > 0.0 {
        let t = (now_ms - win.move_start_ms) as f64 / motion_ms;
        if t >= 1.0 {
            win.set(F_MOVING, false);
            win.x = tx;
            win.y = ty;
            win.w = tw;
            win.h = th;
        } else {
            let e = 1.0 - (1.0 - t.max(0.0)).powi(3);
            let lerp_i = |a: i16, b: i16| (f64::from(a) + f64::from(b - a) * e).round() as i16;
            let lerp_u = |a: u16, b: u16| (f64::from(a) + (f64::from(b) - f64::from(a)) * e).round() as u16;
            win.x = lerp_i(win.fx, tx);
            win.y = lerp_i(win.fy, ty);
            win.w = lerp_u(win.fw, tw);
            win.h = lerp_u(win.fh, th);
        }
    } else if win.has(F_MOVING) {
        win.set(F_MOVING, false);
        win.x = tx;
        win.y = ty;
        win.w = tw;
        win.h = th;
    }
    if !x.is_null() {
        *x = win.x;
    }
    if !y.is_null() {
        *y = win.y;
    }
    if !w.is_null() {
        *w = win.w;
    }
    if !h.is_null() {
        *h = win.h;
    }
    was_moving
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_rect(
    mgr: *const BmFloatMgr,
    id: u8,
    x: *mut i16,
    y: *mut i16,
    w: *mut u16,
    h: *mut u16,
) -> bool {
    let Some(win) = mgr.as_ref().and_then(|m| m.wins.get(id as usize)) else {
        return false;
    };
    if !win.has(F_OPEN) || win.has(F_SHELVED) {
        return false;
    }
    if !x.is_null() {
        *x = win.x;
    }
    if !y.is_null() {
        *y = win.y;
    }
    if !w.is_null() {
        *w = win.w;
    }
    if !h.is_null() {
        *h = win.h;
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_is_open(mgr: *const BmFloatMgr, id: u8) -> bool {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .is_some_and(|w| w.has(F_OPEN) && !w.has(F_SHELVED))
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_is_shelved(mgr: *const BmFloatMgr, id: u8) -> bool {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .is_some_and(|w| w.has(F_OPEN) && w.has(F_SHELVED))
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_is_pinned(mgr: *const BmFloatMgr, id: u8) -> bool {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .is_some_and(|w| w.has(F_PINNED))
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_toggle_pin(mgr: *mut BmFloatMgr, id: u8) -> bool {
    let Some(w) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) else {
        return false;
    };
    let pinned = !w.has(F_PINNED);
    w.set(F_PINNED, pinned);
    if pinned {
        w.set(F_DODGED | F_MOVING, false);
        w.obstructed_pane.clear();
    }
    pinned
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_set_pinned(mgr: *mut BmFloatMgr, id: u8, pinned: bool) {
    if let Some(w) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        w.set(F_PINNED, pinned);
        if pinned {
            w.set(F_DODGED | F_MOVING, false);
            w.obstructed_pane.clear();
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelve_anim(
    mgr: *mut BmFloatMgr,
    now_ms: i64,
    motion_ms: f64,
    x: *mut i16,
    y: *mut i16,
    w: *mut u16,
    h: *mut u16,
) -> bool {
    let Some(m) = mgr.as_mut() else {
        return false;
    };
    let Some((fx, fy, fw, fh, mut start_ms)) = m.shelve_fx else {
        return false;
    };
    if start_ms == 0 {
        start_ms = now_ms;
        m.shelve_fx = Some((fx, fy, fw, fh, start_ms));
    }
    if motion_ms <= 0.0 || now_ms < start_ms {
        m.shelve_fx = None;
        return false;
    }
    let t = (now_ms - start_ms) as f64 / motion_ms;
    if t >= 1.0 {
        m.shelve_fx = None;
        return false;
    }
    let e = 1.0 - (1.0 - t.max(0.0)).powi(3);
    let tx = m.shelf_anchor_x.max(1);
    let ty = m.bar_row.saturating_sub(1) as i16;
    if !x.is_null() {
        *x = (f64::from(fx) + f64::from(tx - fx) * e).round() as i16;
    }
    if !y.is_null() {
        *y = (f64::from(fy) + f64::from(ty - fy) * e).round() as i16;
    }
    if !w.is_null() {
        *w = (f64::from(fw) + (10.0 - f64::from(fw)) * e).round().max(3.0) as u16;
    }
    if !h.is_null() {
        *h = (f64::from(fh) + (2.0 - f64::from(fh)) * e).round().max(2.0) as u16;
    }
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_set_shelf_anchor(
    mgr: *mut BmFloatMgr,
    anchor_x: i16,
    bar_row: u16,
) {
    if let Some(m) = mgr.as_mut() {
        m.shelf_anchor_x = anchor_x.max(0);
        m.bar_row = bar_row;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelve(mgr: *mut BmFloatMgr, id: u8) {
    if let Some(m) = mgr.as_mut() {
        if let Some(w) = m.wins.get_mut(id as usize) {
            if w.has(F_OPEN) {
                if !w.has(F_SHELVED) {
                    m.shelve_fx = Some((w.x, w.y, w.w, w.h, 0));
                }
                w.set(F_SHELVED, true);
                w.set(F_AUTO_SHELVED | F_DODGED | F_MOVING, false);
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_unshelve(mgr: *mut BmFloatMgr, id: u8, now_ms: i64) {
    if let Some(m) = mgr.as_mut() {
        let anchor_x = m.shelf_anchor_x.max(1);
        let anchor_y = m.bar_row.saturating_sub(2) as i16;
        if let Some(w) = m.wins.get_mut(id as usize) {
            if w.has(F_OPEN) && w.has(F_SHELVED) {
                w.fx = anchor_x;
                w.fy = anchor_y;
                w.fw = 12;
                w.fh = 2;
                w.x = anchor_x;
                w.y = anchor_y;
                w.set(F_SHELVED | F_AUTO_SHELVED | F_DODGED, false);
                w.set(F_MOVING, true);
                w.obstructed_pane.clear();
                w.move_start_ms = now_ms;
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelf_count(mgr: *const BmFloatMgr) -> u8 {
    mgr.as_ref().map_or(0, |m| m.shelf_ids().len() as u8)
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_shelf_id_at(mgr: *const BmFloatMgr, index: u8) -> u8 {
    mgr.as_ref()
        .and_then(|m| m.shelf_ids().get(index as usize).copied())
        .unwrap_or(FLOAT_NONE)
}

#[no_mangle]
pub extern "C" fn bm_float_shelf_label(id: u8) -> *const c_char {
    FLOAT_LABELS.get(id as usize).unwrap_or(&c"Window").as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_part_at(
    mgr: *const BmFloatMgr,
    id: u8,
    row: i16,
    col: i16,
) -> u8 {
    mgr.as_ref()
        .and_then(|m| m.wins.get(id as usize))
        .map_or(FloatPart::None as u8, |w| w.part_at(row, col) as u8)
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_pointer(
    mgr: *mut BmFloatMgr,
    id: u8,
    b: u8,
    row: i16,
    col: i16,
    release: bool,
    rows: u16,
    cols: u16,
) -> u8 {
    let ev = mgr.as_mut().and_then(|m| {
        let win = m.wins.get_mut(id as usize)?;
        let (x, y, w, h) = (win.x, win.y, win.w, win.h);
        let ev = win.pointer(b, row, col, release, rows, cols);
        if ev == FloatEvent::Shelved {
            m.shelve_fx = Some((x, y, w, h, 0));
        }
        Some(ev)
    });
    ev.map_or(FloatEvent::None as u8, |e| e as u8)
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn bm_float_on_pane_focus(
    mgr: *mut BmFloatMgr,
    pane_id: *const c_char,
    pane_row: i16,
    pane_col: i16,
    pane_rows: u16,
    pane_cols: u16,
    arows: u16,
    tcols: u16,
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
pub unsafe extern "C" fn bm_shelf_open(mgr: *mut BmFloatMgr, anchor_x: i16) {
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
pub unsafe extern "C" fn bm_shelf_selected(mgr: *const BmFloatMgr) -> u8 {
    mgr.as_ref().map_or(0, |m| m.shelf_sel)
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_set_selected(mgr: *mut BmFloatMgr, sel: u8) {
    if let Some(m) = mgr.as_mut() {
        let len = m.shelf_ids().len();
        if (sel as usize) < len {
            m.shelf_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_place(
    mgr: *const BmFloatMgr,
    arows: u16,
    tcols: u16,
    y: *mut u16,
    x: *mut u16,
    h: *mut u16,
    w: *mut u16,
) {
    let Some(m) = mgr.as_ref() else {
        return;
    };
    let count = m.shelf_ids().len().max(1) as u16;
    let pw = 24u16.min(tcols.max(1));
    let ph = (count + 2).min(arows.max(1));
    let py = arows.saturating_sub(ph);
    let max_x = tcols.saturating_sub(pw) as i16;
    let px = m.shelf_anchor_x.min(max_x).max(0) as u16;
    if !y.is_null() {
        *y = py;
    }
    if !x.is_null() {
        *x = px;
    }
    if !h.is_null() {
        *h = ph;
    }
    if !w.is_null() {
        *w = pw;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_shelf_key(
    mgr: *mut BmFloatMgr,
    key: *const u8,
    len: usize,
    out_pin: *mut bool,
    out_close: *mut bool,
) -> u8 {
    let Some(m) = mgr.as_mut() else {
        return FLOAT_NONE;
    };
    if !out_pin.is_null() {
        *out_pin = false;
    }
    if !out_close.is_null() {
        *out_close = false;
    }
    let bytes = if len == 0 || key.is_null() {
        &[]
    } else {
        slice::from_raw_parts(key, len)
    };
    let ids = m.shelf_ids();
    if ids.is_empty() {
        m.shelf_open = false;
        if !out_close.is_null() {
            *out_close = true;
        }
        return FLOAT_NONE;
    }
    let count = ids.len() as u8;
    if bytes == b"\x1b[A" || bytes == b"\x1bOA" {
        m.shelf_sel = (m.shelf_sel + count - 1) % count;
        return FLOAT_NONE;
    }
    if bytes == b"\x1b[B" || bytes == b"\x1bOB" {
        m.shelf_sel = (m.shelf_sel + 1) % count;
        return FLOAT_NONE;
    }
    if bytes == b"\r" || bytes == b"\n" || bytes == b"p" || bytes == b"P" {
        let id = ids[(m.shelf_sel.min(count - 1)) as usize];
        if !out_pin.is_null() {
            *out_pin = bytes == b"p" || bytes == b"P";
        }
        if !out_close.is_null() {
            *out_close = true;
        }
        m.shelf_open = false;
        return id;
    }
    m.shelf_open = false;
    if !out_close.is_null() {
        *out_close = true;
    }
    FLOAT_NONE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpinned_dodges_in_multi_pane_and_restores_on_leave() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[1].open_at(0, 0, 30, 12, 0, 0);
        assert!(mgr.on_pane_focus("p1", (0, 0, 40, 30), 30, 100, 1000, FLOAT_NONE));
        assert!(mgr.wins[1].has(F_DODGED));
        assert!(!mgr.wins[1].has(F_SHELVED));
        assert_eq!((mgr.wins[1].ax, mgr.wins[1].ay), (55, 9));
        assert!(mgr.on_pane_focus("p2", (50, 0, 50, 30), 30, 100, 2000, FLOAT_NONE));
        assert!(!mgr.wins[1].has(F_DODGED));
    }

    #[test]
    fn single_pane_dodges_top_right_and_pinned_stays_locked() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[4].open_at(10, 4, 50, 16, 44, 11);
        mgr.wins[1].open_at(1, 1, 30, 12, 0, 0);
        mgr.wins[1].set(F_PINNED, true);

        assert!(mgr.on_pane_focus("p1", (0, 0, 80, 24), 24, 80, 1000, FLOAT_NONE));
        assert!(mgr.wins[4].has(F_DODGED) && !mgr.wins[4].has(F_SHELVED));
        assert_eq!((mgr.wins[4].ax, mgr.wins[4].ay), (28, 1));
        assert!(!mgr.wins[1].has(F_SHELVED) && !mgr.wins[1].has(F_DODGED));
        assert_eq!((mgr.wins[1].ux, mgr.wins[1].uy), (1, 1));
        assert_eq!((mgr.wins[4].ux, mgr.wins[4].uy, mgr.wins[4].uw, mgr.wins[4].uh), (10, 4, 50, 16));
        // The home corner still covers the divider at (59, 19).
        assert!(mgr.on_pane_focus("p2", (60, 20, 20, 4), 24, 80, 2000, FLOAT_NONE));
        assert!(mgr.wins[4].has(F_DODGED));
        assert!(mgr.wins[4].ax + 50 <= 59 || mgr.wins[4].ay + 16 <= 19);
        assert!(mgr.on_pane_focus("p3", (61, 20, 19, 4), 24, 80, 3000, FLOAT_NONE));
        assert!(!mgr.wins[4].has(F_DODGED));
    }

    #[test]
    fn active_unpinned_floater_is_not_dodged_or_shelved() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[1].open_at(1, 1, 49, 14, 0, 0);
        assert!(!mgr.on_pane_focus("p1", (0, 0, 80, 24), 24, 80, 1000, 1));
        assert!(mgr.wins[1].has(F_OPEN) && !mgr.wins[1].has(F_SHELVED) && !mgr.wins[1].has(F_DODGED));
        assert!(mgr.on_pane_focus("p1", (0, 0, 80, 24), 24, 80, 2000, FLOAT_NONE));
        assert!(mgr.wins[1].has(F_DODGED) && !mgr.wins[1].has(F_SHELVED));
        assert_eq!((mgr.wins[1].ax, mgr.wins[1].ay), (29, 1));
        // Keep the window visible in the largest free area even if it overlaps.
        let mut mp = BmFloatMgr::new();
        mp.wins[1].open_at(1, 1, 60, 20, 0, 0);
        assert!(mp.on_pane_focus("p1", (25, 0, 50, 24), 24, 80, 1000, FLOAT_NONE));
        assert!(mp.wins[1].has(F_DODGED) && !mp.wins[1].has(F_SHELVED));
        assert_eq!((mp.wins[1].ax, mp.wins[1].ay), (0, 2));
    }

    #[test]
    fn manual_shelve_stays_shelved_across_focus_changes() {
        let mut mgr = BmFloatMgr::new();
        mgr.wins[0].open_at(20, 2, 40, 14, 28, 6);
        mgr.wins[0].set(F_SHELVED, true);
        mgr.wins[0].set(F_AUTO_SHELVED, false);
        assert!(!mgr.on_pane_focus("p1", (0, 0, 10, 10), 30, 100, 1000, FLOAT_NONE));
        assert!(mgr.wins[0].has(F_SHELVED));
    }
}
