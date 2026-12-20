//! Non-destructive, viewport-preserving pane zoom/peek state, centered
//! `"Add to bar"` quick-peek terminal buttons, Window Panel double-click
//! detection, and the Window Panel right-click context menu model.
use libc::{c_char, c_int};
use std::ffi::{CStr, CString};
use std::slice;

const DOUBLE_CLICK_MS: i64 = 400;
const MENU_W_MAX: i32 = 30;
const MENU_W_MIN: i32 = 16;

#[repr(C)]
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
}

struct MenuItem {
    label: CString,
    usable: bool,
    action: MenuAct,
    shortcut: u8,
}

pub struct BmZoomPeek {
    zoomed_id: Option<CString>,
    return_focus_id: Option<String>,
    bar_panes: Vec<CString>,
    last_click_id: String,
    last_click_ms: i64,
    menu_open: bool,
    menu_pane_id: CString,
    menu_title: CString,
    menu_target_slot: c_int,
    menu_row: c_int,
    menu_col: c_int,
    menu_sel: usize,
    menu_items: Vec<MenuItem>,
}

const EMPTY_CSTR: &CStr = c"";

impl BmZoomPeek {
    fn new() -> Self {
        Self {
            zoomed_id: None,
            return_focus_id: None,
            bar_panes: Vec::new(),
            last_click_id: String::new(),
            last_click_ms: 0,
            menu_open: false,
            menu_pane_id: CString::default(),
            menu_title: CString::default(),
            menu_target_slot: -1,
            menu_row: 0,
            menu_col: 0,
            menu_sel: 0,
            menu_items: Vec::new(),
        }
    }

    fn toggle_zoom(&mut self, target_id: &str, current_focus_id: &str, allow_single: bool) -> (c_int, Option<String>) {
        if target_id.is_empty() {
            return (-1, None);
        }
        if let Some(ref cur) = self.zoomed_id {
            if cur.to_str().ok() == Some(target_id) {
                let restore = self.return_focus_id.take();
                self.zoomed_id = None;
                return (0, restore);
            }
            // Switching zoom directly to another pane preserves the original return focus.
            self.zoomed_id = CString::new(target_id).ok();
            return (1, None);
        }
        if !allow_single {
            return (-1, None);
        }
        self.zoomed_id = CString::new(target_id).ok();
        self.return_focus_id = (!current_focus_id.is_empty()).then(|| current_focus_id.to_owned());
        (1, None)
    }

    fn exit_zoom(&mut self) -> Option<String> {
        self.zoomed_id.take()?;
        self.return_focus_id.take()
    }

    fn on_pane_gone(&mut self, pane_id: &str) -> (bool, Option<String>) {
        self.bar_panes.retain(|p| p.to_str().ok() != Some(pane_id));
        if self.last_click_id == pane_id {
            self.last_click_id.clear();
            self.last_click_ms = 0;
        }
        if self.return_focus_id.as_deref() == Some(pane_id) {
            self.return_focus_id = None;
        }
        let exited = self
            .zoomed_id
            .as_ref()
            .and_then(|s| s.to_str().ok())
            == Some(pane_id);
        if exited {
            self.zoomed_id = None;
            (true, self.return_focus_id.take())
        } else {
            (false, None)
        }
    }

    fn has_bar_pane(&self, pane_id: &str) -> bool {
        self.bar_panes.iter().any(|p| p.to_str().ok() == Some(pane_id))
    }

    fn toggle_bar_pane(&mut self, pane_id: &str) -> bool {
        if pane_id.is_empty() {
            return false;
        }
        if let Some(pos) = self.bar_panes.iter().position(|p| p.to_str().ok() == Some(pane_id)) {
            self.bar_panes.remove(pos);
            false
        } else if let Ok(c) = CString::new(pane_id) {
            self.bar_panes.push(c);
            true
        } else {
            false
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
            self.last_click_id = pane_id.to_owned();
            self.last_click_ms = now_ms;
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn open_menu(
        &mut self,
        pane_id: &str,
        title: &str,
        has_record: bool,
        is_remote: bool,
        is_zoomed: bool,
        free_slot: c_int,
        row: c_int,
        col: c_int,
    ) {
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
        self.menu_pane_id = CString::new(pane_id).unwrap_or_default();
        self.menu_title = CString::new(title).unwrap_or_default();
        self.menu_target_slot = free_slot;
        self.menu_row = row;
        self.menu_col = col;
        self.menu_sel = self.menu_items.iter().position(|it| it.usable).unwrap_or(0);
    }

    fn close_menu(&mut self) {
        self.menu_open = false;
        self.menu_pane_id = CString::default();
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
            let next = (self.menu_sel as isize + by).rem_euclid(len as isize) as usize;
            self.menu_sel = next;
            if self.menu_items[next].usable {
                return;
            }
        }
    }

    fn place_menu(&self, arows: c_int, tcols: c_int) -> (c_int, c_int, c_int, c_int) {
        let title_cols = self.menu_title.to_str().map_or(0, |s| s.chars().count()) as c_int;
        let item_cols = self
            .menu_items
            .iter()
            .map(|it| it.label.to_str().map_or(0, |s| s.chars().count()) as c_int)
            .max()
            .unwrap_or(0);
        let w = (title_cols.max(item_cols) + 6).clamp(MENU_W_MIN, MENU_W_MAX);
        let h = self.menu_items.len() as c_int + 2;
        let mut y = self.menu_row;
        let mut x = self.menu_col;
        if y + h > arows {
            y = arows - h;
        }
        if x + w > tcols {
            x = tcols - w;
        }
        (y.max(0), x.max(0), h, w)
    }

    fn menu_key(&mut self, key: &[u8]) -> (MenuAct, bool) {
        let up = key == b"\x1b[A" || key == b"\x1bOA";
        let down = key == b"\x1b[B" || key == b"\x1bOB";
        if up || down {
            self.step_menu(if up { -1 } else { 1 });
            return (MenuAct::None, false);
        }
        if key == b"\r" || key == b"\n" {
            if let Some(it) = self.menu_items.get(self.menu_sel) {
                if it.usable {
                    let act = it.action;
                    return (act, true);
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

unsafe fn write_opt_cstr(dst: *mut c_char, cap: usize, value: Option<&str>) {
    if dst.is_null() || cap == 0 {
        return;
    }
    let bytes = value.unwrap_or("").as_bytes();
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
    !z.is_null() && (*z).zoomed_id.is_some()
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_pane_id(z: *const BmZoomPeek) -> *const c_char {
    if z.is_null() {
        return EMPTY_CSTR.as_ptr();
    }
    (*z).zoomed_id.as_deref().unwrap_or(EMPTY_CSTR).as_ptr()
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_toggle(
    z: *mut BmZoomPeek,
    target_id: *const c_char,
    current_focus_id: *const c_char,
    allow_single: bool,
    restore_focus: *mut c_char,
    cap: usize,
) -> c_int {
    if z.is_null() {
        return -1;
    }
    let (rc, restore) = (*z).toggle_zoom(
        cstr_or_empty(target_id),
        cstr_or_empty(current_focus_id),
        allow_single,
    );
    write_opt_cstr(restore_focus, cap, restore.as_deref());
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
    let was = (*z).zoomed_id.is_some();
    let restore = (*z).exit_zoom();
    write_opt_cstr(restore_focus, cap, restore.as_deref());
    was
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
    write_opt_cstr(restore_focus, cap, restore.as_deref());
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
pub unsafe extern "C" fn bm_zoom_bar_count(z: *const BmZoomPeek) -> usize {
    if z.is_null() { 0 } else { (*z).bar_panes.len() }
}

#[no_mangle]
pub unsafe extern "C" fn bm_zoom_bar_at(z: *const BmZoomPeek, index: usize) -> *const c_char {
    let Some(z) = z.as_ref() else {
        return EMPTY_CSTR.as_ptr();
    };
    z.bar_panes.get(index).map_or(EMPTY_CSTR.as_ptr(), |s| s.as_ptr())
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
    has_record: bool,
    is_remote: bool,
    is_zoomed: bool,
    free_slot: c_int,
    row: c_int,
    col: c_int,
) {
    if !z.is_null() {
        (*z).open_menu(
            cstr_or_empty(pane_id),
            cstr_or_empty(title),
            has_record,
            is_remote,
            is_zoomed,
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
    if z.is_null() { EMPTY_CSTR.as_ptr() } else { (*z).menu_pane_id.as_ptr() }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_target_slot(z: *const BmZoomPeek) -> c_int {
    if z.is_null() { -1 } else { (*z).menu_target_slot }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_count(z: *const BmZoomPeek) -> usize {
    if z.is_null() { 0 } else { (*z).menu_items.len() }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_label(z: *const BmZoomPeek, index: usize) -> *const c_char {
    let Some(z) = z.as_ref() else {
        return EMPTY_CSTR.as_ptr();
    };
    z.menu_items.get(index).map_or(EMPTY_CSTR.as_ptr(), |it| it.label.as_ptr())
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_usable(z: *const BmZoomPeek, index: usize) -> bool {
    z.as_ref().is_some_and(|z| z.menu_items.get(index).is_some_and(|it| it.usable))
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_action(z: *const BmZoomPeek, index: usize) -> c_int {
    z.as_ref().map_or(0, |z| z.menu_items.get(index).map_or(0, |it| it.action as c_int))
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_selected(z: *const BmZoomPeek) -> usize {
    if z.is_null() { 0 } else { (*z).menu_sel }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_set_selected(z: *mut BmZoomPeek, sel: usize) {
    if let Some(z) = z.as_mut() {
        if z.menu_items.get(sel).is_some_and(|it| it.usable) {
            z.menu_sel = sel;
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_pane_menu_place(
    z: *const BmZoomPeek,
    arows: c_int,
    tcols: c_int,
    y: *mut c_int,
    x: *mut c_int,
    h: *mut c_int,
    w: *mut c_int,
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
) -> c_int {
    if z.is_null() || (len > 0 && key.is_null()) {
        return MenuAct::None as c_int;
    }
    let bytes = if len == 0 { &[] } else { slice::from_raw_parts(key, len) };
    let (act, close) = (*z).menu_key(bytes);
    if !out_close.is_null() {
        *out_close = close;
    }
    act as c_int
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_switch_preserves_original_return_focus_and_cleans_up() {
        let mut z = BmZoomPeek::new();
        assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
        assert_eq!(z.zoomed_id.as_deref(), Some(c"p2"));
        // Switching to p3 keeps original return_focus_id ("p1").
        assert_eq!(z.toggle_zoom("p3", "p2", true), (1, None));
        assert_eq!(z.toggle_zoom("p3", "p3", true), (0, Some("p1".into())));
        assert!(z.zoomed_id.is_none());

        // Single-pane toggle denied when allow_single=false.
        assert_eq!(z.toggle_zoom("p1", "p1", false), (-1, None));

        // Pane gone clears both bar pin and active zoom.
        assert!(z.toggle_bar_pane("p2"));
        assert!(z.has_bar_pane("p2"));
        assert_eq!(z.toggle_zoom("p2", "p1", true), (1, None));
        assert_eq!(z.on_pane_gone("p2"), (true, Some("p1".into())));
        assert!(!z.has_bar_pane("p2"));
        assert!(z.zoomed_id.is_none());
    }

    #[test]
    fn double_click_detector_respects_400ms_window() {
        let mut z = BmZoomPeek::new();
        assert!(!z.panel_click("p1", 1000));
        assert!(z.panel_click("p1", 1300));
        // Third click starts a fresh pair.
        assert!(!z.panel_click("p1", 1350));
        assert!(!z.panel_click("p1", 1800));
        assert!(!z.panel_click("p2", 1850));
    }

    #[test]
    fn menu_handles_empty_partial_and_full_windows() {
        let mut z = BmZoomPeek::new();
        // Empty window with free slot.
        z.open_menu("", "Window 3", false, false, false, 8, 5, 10);
        assert_eq!(z.menu_items.len(), 2);
        assert_eq!(z.menu_items[0].action, MenuAct::NewTerm);
        assert!(z.menu_items[0].usable);
        assert_eq!(z.menu_items[1].action, MenuAct::Attach);
        assert_eq!(z.menu_key(b"n"), (MenuAct::NewTerm, true));

        // Existing pane in a partially filled window shows Add to bar + New terminal + Attach...
        z.open_menu("abc123def456", "builder", true, false, false, 9, 5, 10);
        assert!(z.menu_items.iter().any(|it| it.action == MenuAct::BarToggle && it.label.to_str() == Ok("Add to bar")));
        assert!(z.menu_items.iter().any(|it| it.action == MenuAct::NewTerm));
        assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Attach));

        // Full window hides New terminal / Attach... on pane menu; Edit disabled on remote.
        z.toggle_bar_pane("abc123def456");
        z.open_menu("abc123def456", "builder", true, true, true, -1, 5, 10);
        assert!(!z.menu_items.iter().any(|it| it.action == MenuAct::NewTerm));
        assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Zoom && it.label.to_str() == Ok("Zoom off")));
        assert!(z.menu_items.iter().any(|it| it.action == MenuAct::BarToggle && it.label.to_str() == Ok("Remove from bar")));
        assert!(z.menu_items.iter().any(|it| it.action == MenuAct::Edit && !it.usable));
    }
}
