//! Non-destructive, viewport-preserving pane zoom/peek state, centered
//! `"Add to bar"` quick-peek terminal buttons, Window Panel double-click
//! detection, and the Window Panel right-click context menu model.
use crate::fixed_id::FixedId;
use libc::c_char;
use std::ffi::{CStr, CString};
use std::slice;

const DOUBLE_CLICK_MS: i64 = 400;
const MENU_W_MAX: i32 = 30;
const MENU_W_MIN: i32 = 16;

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

const _: () = {
    assert!(core::mem::size_of::<MenuAct>() == 1);
};

struct MenuItem {
    label: CString,
    usable: bool,
    action: MenuAct,
    shortcut: u8,
}

pub struct BmZoomPeek {
    zoomed_id: FixedId,
    return_focus_id: FixedId,
    last_click_id: FixedId,
    menu_pane_id: FixedId,
    bar_panes: Vec<FixedId>,
    last_click_ms: i64,
    menu_open: bool,
    menu_sel: u8,
    menu_target_slot: i16,
    menu_row: i16,
    menu_col: i16,
    menu_title: CString,
    menu_items: Vec<MenuItem>,
}

const EMPTY_CSTR: &CStr = c"";

impl BmZoomPeek {
    fn new() -> Self {
        Self {
            zoomed_id: FixedId::EMPTY,
            return_focus_id: FixedId::EMPTY,
            last_click_id: FixedId::EMPTY,
            menu_pane_id: FixedId::EMPTY,
            bar_panes: Vec::new(),
            last_click_ms: 0,
            menu_open: false,
            menu_sel: 0,
            menu_target_slot: -1,
            menu_row: 0,
            menu_col: 0,
            menu_title: CString::default(),
            menu_items: Vec::new(),
        }
    }

    fn take_return_focus(&mut self) -> Option<FixedId> {
        if self.return_focus_id.is_empty() {
            None
        } else {
            let id = self.return_focus_id;
            self.return_focus_id.clear();
            Some(id)
        }
    }

    fn toggle_zoom(&mut self, target_id: &str, current_focus_id: &str, allow_single: bool) -> (i8, Option<FixedId>) {
        if target_id.is_empty() {
            return (-1, None);
        }
        if !self.zoomed_id.is_empty() {
            if self.zoomed_id == target_id {
                self.zoomed_id.clear();
                return (0, self.take_return_focus());
            }
            self.zoomed_id.set(target_id);
            return (1, None);
        }
        if !allow_single {
            return (-1, None);
        }
        self.zoomed_id.set(target_id);
        self.return_focus_id.set(current_focus_id);
        (1, None)
    }

    fn exit_zoom(&mut self) -> Option<FixedId> {
        if self.zoomed_id.is_empty() {
            return None;
        }
        self.zoomed_id.clear();
        self.take_return_focus()
    }

    pub(crate) fn follow_zoom(&mut self, pane_id: &str) {
        if !self.zoomed_id.is_empty() && !pane_id.is_empty() {
            self.zoomed_id.set(pane_id);
        }
    }

    fn on_pane_gone(&mut self, pane_id: &str) -> (bool, Option<FixedId>) {
        self.bar_panes.retain(|p| p != &pane_id);
        if self.last_click_id == pane_id {
            self.last_click_id.clear();
            self.last_click_ms = 0;
        }
        if self.return_focus_id == pane_id {
            self.return_focus_id.clear();
        }
        if self.zoomed_id == pane_id {
            self.zoomed_id.clear();
            (true, self.take_return_focus())
        } else {
            (false, None)
        }
    }

    fn has_bar_pane(&self, pane_id: &str) -> bool {
        self.bar_panes.iter().any(|p| p == &pane_id)
    }

    fn toggle_bar_pane(&mut self, pane_id: &str) -> bool {
        if pane_id.is_empty() {
            return false;
        }
        if let Some(pos) = self.bar_panes.iter().position(|p| p == &pane_id) {
            self.bar_panes.remove(pos);
            false
        } else {
            self.bar_panes.push(FixedId::from_str(pane_id));
            true
        }
    }

    fn panel_click(&mut self, pane_id: &str, now_ms: i64) -> bool {
        if pane_id.is_empty() {
            self.last_click_id.clear();
            self.last_click_ms = 0;
            return false;
        }
        let twice = self.last_click_id == pane_id
            && self.last_click_ms > 0
            && now_ms >= self.last_click_ms
            && now_ms - self.last_click_ms < DOUBLE_CLICK_MS;
        if twice {
            self.last_click_id.clear();
            self.last_click_ms = 0;
            true
        } else {
            self.last_click_id.set(pane_id);
            self.last_click_ms = now_ms;
            false
        }
    }

    fn open_menu(
        &mut self,
        pane_id: &str,
        title: &str,
        flags: u8,
        free_slot: i16,
        row: i16,
        col: i16,
    ) {
        let has_record = (flags & PM_F_HAS_RECORD) != 0;
        let is_remote = (flags & PM_F_IS_REMOTE) != 0;
        let is_zoomed = (flags & PM_F_IS_ZOOMED) != 0;
        self.menu_items.clear();
        let push = |items: &mut Vec<MenuItem>, label: &str, usable: bool, action: MenuAct, shortcut: u8| {
            items.push(MenuItem {
                label: CString::new(label).unwrap_or_default(),
                usable,
                action,
                shortcut,
            });
        };
        if !pane_id.is_empty() {
            push(
                &mut self.menu_items,
                if is_zoomed { "Zoom off" } else { "Zoom" },
                true,
                MenuAct::Zoom,
                b'z',
            );
            let pinned = self.has_bar_pane(pane_id);
            push(
                &mut self.menu_items,
                if pinned { "Remove from bar" } else { "Add to bar" },
                has_record,
                MenuAct::BarToggle,
                b'b',
            );
            push(&mut self.menu_items, "Fit pane", true, MenuAct::FitSize, b'f');
            if free_slot >= 0 {
                push(&mut self.menu_items, "New terminal", true, MenuAct::NewTerm, b'n');
                push(&mut self.menu_items, "Attach...", true, MenuAct::Attach, b'a');
            }
            push(&mut self.menu_items, "Info", has_record, MenuAct::Info, b'i');
            push(&mut self.menu_items, "Edit", has_record && !is_remote, MenuAct::Edit, b'e');
            push(&mut self.menu_items, "Save", has_record, MenuAct::Save, b's');
            push(&mut self.menu_items, "Detach", true, MenuAct::Detach, b'd');
            push(&mut self.menu_items, "Kill", has_record, MenuAct::Kill, b'k');
        } else {
            let can_create = free_slot >= 0;
            push(&mut self.menu_items, "New terminal", can_create, MenuAct::NewTerm, b'n');
            push(&mut self.menu_items, "Attach...", can_create, MenuAct::Attach, b'a');
        }
        self.menu_open = true;
        self.menu_pane_id.set(pane_id);
        self.menu_title = CString::new(title).unwrap_or_default();
        self.menu_target_slot = free_slot;
        self.menu_row = row;
        self.menu_col = col;
        self.menu_sel = self.menu_items.iter().position(|it| it.usable).unwrap_or(0) as u8;
    }

    fn close_menu(&mut self) {
        self.menu_open = false;
        self.menu_pane_id.clear();
        self.menu_items.clear();
        self.menu_sel = 0;
        self.menu_target_slot = -1;
    }

    fn step_menu(&mut self, by: isize) {
        let len = self.menu_items.len();
        if len == 0 {
            return;
        }
        for _ in 0..len {
            let next = (isize::from(self.menu_sel) + by).rem_euclid(len as isize) as usize;
            self.menu_sel = next as u8;
            if self.menu_items[next].usable {
                return;
            }
        }
    }

    fn place_menu(&self, arows: u16, tcols: u16) -> (u16, u16, u16, u16) {
        let title_cols = self.menu_title.to_str().map_or(0, |s| s.chars().count()) as i32;
        let item_cols = self
            .menu_items
            .iter()
            .map(|it| it.label.to_str().map_or(0, |s| s.chars().count()) as i32)
            .max()
            .unwrap_or(0);
        let w = (title_cols.max(item_cols) + 6).clamp(MENU_W_MIN, MENU_W_MAX);
        let h = self.menu_items.len() as i32 + 2;
        let mut y = i32::from(self.menu_row);
        let mut x = i32::from(self.menu_col);
        if y + h > i32::from(arows) {
            y = i32::from(arows) - h;
        }
        if x + w > i32::from(tcols) {
            x = i32::from(tcols) - w;
        }
        (y.max(0) as u16, x.max(0) as u16, h.max(0) as u16, w.max(0) as u16)
    }

    fn menu_key(&mut self, key: &[u8]) -> (MenuAct, bool) {
        let up = key == b"\x1b[A" || key == b"\x1bOA";
        let down = key == b"\x1b[B" || key == b"\x1bOB";
        if up || down {
            self.step_menu(if up { -1 } else { 1 });
            return (MenuAct::None, false);
        }
        if key == b"\r" || key == b"\n" {
            if let Some(it) = self.menu_items.get(self.menu_sel as usize) {
                if it.usable {
                    return (it.action, true);
                }
            }
            return (MenuAct::None, false);
        }
        if key.len() == 1 {
            let lower = key[0].to_ascii_lowercase();
            if let Some(it) = self.menu_items.iter().find(|it| it.usable && it.shortcut == lower) {
                return (it.action, true);
            }
        }
        self.close_menu();
        (MenuAct::None, true)
    }
}

unsafe fn cstr_or_empty<'a>(ptr: *const c_char) -> &'a str {
    if ptr.is_null() {
        ""
    } else {
        CStr::from_ptr(ptr).to_str().unwrap_or("")
    }
}

unsafe fn write_opt_cstr(dst: *mut c_char, cap: usize, value: Option<FixedId>) {
    if dst.is_null() || cap == 0 {
        return;
    }
    let bytes = value.as_ref().map_or(&[][..], |v| v.as_str().as_bytes());
    let n = bytes.len().min(cap - 1);
    std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), dst, n);
    *dst.add(n) = 0;
}

#[no_mangle]
pub extern "C" fn bm_zoom_peek_open() -> *mut BmZoomPeek {
    Box::into_raw(Box::new(BmZoomPeek::new()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_peek_close(z: *mut BmZoomPeek) {
    if !z.is_null() {
        drop(Box::from_raw(z));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_active(z: *const BmZoomPeek) -> bool {
    !z.is_null() && !(*z).zoomed_id.is_empty()
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_pane_id(z: *const BmZoomPeek) -> *const c_char {
    if z.is_null() || (*z).zoomed_id.is_empty() {
        EMPTY_CSTR.as_ptr()
    } else {
        (*z).zoomed_id.as_c_ptr()
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_toggle(
    z: *mut BmZoomPeek,
    target_id: *const c_char,
    current_focus_id: *const c_char,
    allow_single: bool,
    restore_focus: *mut c_char,
    cap: usize,
) -> i8 {
    if z.is_null() {
        return -1;
    }
    let (rc, restore) = (*z).toggle_zoom(
        cstr_or_empty(target_id),
        cstr_or_empty(current_focus_id),
        allow_single,
    );
    write_opt_cstr(restore_focus, cap, restore);
    rc
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_exit(
    z: *mut BmZoomPeek,
    restore_focus: *mut c_char,
    cap: usize,
) -> bool {
    if z.is_null() {
        return false;
    }
    let was = !(*z).zoomed_id.is_empty();
    let restore = (*z).exit_zoom();
    write_opt_cstr(restore_focus, cap, restore);
    was
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_follow(z: *mut BmZoomPeek, pane_id: *const c_char) {
    if !z.is_null() {
        (*z).follow_zoom(cstr_or_empty(pane_id));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_on_pane_gone(
    z: *mut BmZoomPeek,
    pane_id: *const c_char,
    restore_focus: *mut c_char,
    cap: usize,
) -> bool {
    if z.is_null() {
        return false;
    }
    let (exited, restore) = (*z).on_pane_gone(cstr_or_empty(pane_id));
    write_opt_cstr(restore_focus, cap, restore);
    exited
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_bar_has(z: *const BmZoomPeek, pane_id: *const c_char) -> bool {
    !z.is_null() && (*z).has_bar_pane(cstr_or_empty(pane_id))
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_bar_toggle(z: *mut BmZoomPeek, pane_id: *const c_char) -> bool {
    !z.is_null() && (*z).toggle_bar_pane(cstr_or_empty(pane_id))
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_bar_count(z: *const BmZoomPeek) -> u8 {
    if z.is_null() {
        0
    } else {
        (*z).bar_panes.len().min(u8::MAX as usize) as u8
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_bar_at(z: *const BmZoomPeek, index: u8) -> *const c_char {
    let Some(z) = z.as_ref() else {
        return EMPTY_CSTR.as_ptr();
    };
    z.bar_panes.get(index as usize).map_or(EMPTY_CSTR.as_ptr(), FixedId::as_c_ptr)
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_panel_click(
    z: *mut BmZoomPeek,
    pane_id: *const c_char,
    now_ms: i64,
) -> bool {
    !z.is_null() && (*z).panel_click(cstr_or_empty(pane_id), now_ms)
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_open(
    z: *mut BmZoomPeek,
    pane_id: *const c_char,
    title: *const c_char,
    flags: u8,
    free_slot: i16,
    row: i16,
    col: i16,
) {
    if !z.is_null() {
        (*z).open_menu(
            cstr_or_empty(pane_id),
            cstr_or_empty(title),
            flags,
            free_slot,
            row,
            col,
        );
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_close(z: *mut BmZoomPeek) {
    if !z.is_null() {
        (*z).close_menu();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_is_open(z: *const BmZoomPeek) -> bool {
    !z.is_null() && (*z).menu_open
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_title(z: *const BmZoomPeek) -> *const c_char {
    if z.is_null() { EMPTY_CSTR.as_ptr() } else { (*z).menu_title.as_ptr() }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_target_id(z: *const BmZoomPeek) -> *const c_char {
    if z.is_null() || (*z).menu_pane_id.is_empty() {
        EMPTY_CSTR.as_ptr()
    } else {
        (*z).menu_pane_id.as_c_ptr()
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_target_slot(z: *const BmZoomPeek) -> i16 {
    if z.is_null() { -1 } else { (*z).menu_target_slot }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_count(z: *const BmZoomPeek) -> u8 {
    if z.is_null() { 0 } else { (*z).menu_items.len() as u8 }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_label(z: *const BmZoomPeek, index: u8) -> *const c_char {
    let Some(z) = z.as_ref() else {
        return EMPTY_CSTR.as_ptr();
    };
    z.menu_items.get(index as usize).map_or(EMPTY_CSTR.as_ptr(), |it| it.label.as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_usable(z: *const BmZoomPeek, index: u8) -> bool {
    z.as_ref().is_some_and(|z| z.menu_items.get(index as usize).is_some_and(|it| it.usable))
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_action(z: *const BmZoomPeek, index: u8) -> u8 {
    z.as_ref().map_or(0, |z| z.menu_items.get(index as usize).map_or(0, |it| it.action as u8))
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_selected(z: *const BmZoomPeek) -> u8 {
    if z.is_null() { 0 } else { (*z).menu_sel }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_set_selected(z: *mut BmZoomPeek, sel: u8) {
    if let Some(z) = z.as_mut() {
        if z.menu_items.get(sel as usize).is_some_and(|it| it.usable) {
            z.menu_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_place(
    z: *const BmZoomPeek,
    arows: u16,
    tcols: u16,
    y: *mut u16,
    x: *mut u16,
    h: *mut u16,
    w: *mut u16,
) {
    if z.is_null() || y.is_null() || x.is_null() || h.is_null() || w.is_null() {
        return;
    }
    let (py, px, ph, pw) = (*z).place_menu(arows, tcols);
    *y = py;
    *x = px;
    *h = ph;
    *w = pw;
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_key(
    z: *mut BmZoomPeek,
    key: *const u8,
    len: usize,
    out_close: *mut bool,
) -> u8 {
    if z.is_null() || (len > 0 && key.is_null()) {
        return MenuAct::None as u8;
    }
    let bytes = if len == 0 { &[] } else { slice::from_raw_parts(key, len) };
    let (act, close) = (*z).menu_key(bytes);
    if !out_close.is_null() {
        *out_close = close;
    }
    act as u8
}

#[cfg(test)]
#[path = "zoom_peek_tests.rs"]
mod tests;
