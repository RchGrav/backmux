//! Bottom-bar layout engine, rank shortening/dropping, Left/Right Button
//! Manager with deterministic inward stacking, and `bar-layout` persistence.
use libc::{c_char, c_int};
use std::ffi::CStr;
use std::slice;

pub const BTN_COUNT: usize = 16;

const BTN_NAMES: [&str; BTN_COUNT] = [
    "counters", "chat", "info", "records", "move", "lock", "slide", "equal",
    "help", "stats", "clock", "todo", "agents", "effects", "vault", "server",
];

const BTN_LABELS: [&CStr; BTN_COUNT] = [
    c"Counters [tty]/[run]/[end]",
    c"Chat handle",
    c"Info (name bars)",
    c"Records",
    c"Move",
    c"Lock",
    c"Slide",
    c"Equal (=)",
    c"Help (?)",
    c"CPU / MEM",
    c"Clock",
    c"Todo",
    c"Agents",
    c"Effects",
    c"Vault",
    c"Server",
];

/// Clean pure-mux default bar: no AI/agent buttons (`Todo`, `Agents`) and no
/// Easter-egg `Effects` button out of the box.
const DEFAULT_LEFT: [usize; 3] = [0, 1, 2]; // counters, chat, info
const DEFAULT_RIGHT: [usize; 8] = [3, 4, 5, 6, 7, 8, 9, 10]; // records..clock

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BarItemIn {
    pub btn_id: c_int,
    pub group: c_int,
    pub rank: c_int,
    pub brief_rank: c_int,
    pub full_w: c_int,
    pub brief_w: c_int,
    pub action: c_int,
    pub payload: c_int,
    pub slot_index: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarItemOut {
    pub slot_index: c_int,
    pub x0: c_int,
    pub x1: c_int,
    pub group: c_int,
    pub action: c_int,
    pub payload: c_int,
    pub use_brief: bool,
}

pub struct BmBar {
    left_order: Vec<usize>,
    right_order: Vec<usize>,
    preferred_side: [u8; BTN_COUNT], // 0 = left, 2 = right
    pub(crate) menu_open: bool,
    pub(crate) menu_anchor_x: c_int,
    pub(crate) menu_sel: usize,
    pub(crate) btns_open: bool,
    pub(crate) btns_sel: usize,
}

impl BmBar {
    fn new() -> Self {
        let mut bar = Self {
            left_order: Vec::new(),
            right_order: Vec::new(),
            preferred_side: [2; BTN_COUNT],
            menu_open: false,
            menu_anchor_x: 1,
            menu_sel: 0,
            btns_open: false,
            btns_sel: 0,
        };
        bar.reset();
        bar
    }

    pub(crate) fn reset(&mut self) {
        self.left_order = DEFAULT_LEFT.to_vec();
        self.right_order = DEFAULT_RIGHT.to_vec();
        self.preferred_side = [2; BTN_COUNT];
        for id in DEFAULT_LEFT {
            self.preferred_side[id] = 0;
        }
        // Optional AI buttons default to Left side when toggled on later.
        self.preferred_side[11] = 0; // todo
        self.preferred_side[12] = 0; // agents
        self.preferred_side[13] = 0; // effects
    }

    fn btn_from_name(name: &str) -> Option<usize> {
        BTN_NAMES.iter().position(|&n| n == name.trim())
    }

    pub(crate) fn load(&mut self, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            self.reset();
            return;
        }
        let mut left = Vec::new();
        let mut right = Vec::new();
        let mut seen = [false; BTN_COUNT];
        let mut valid_any = false;
        for part in value.split(';') {
            let Some((side, list)) = part.split_once(':') else {
                continue;
            };
            let target = match side.trim() {
                "L" | "l" => &mut left,
                "R" | "r" => &mut right,
                _ => continue,
            };
            valid_any = true;
            for tok in list.split(',').filter(|t| !t.trim().is_empty()) {
                if let Some(id) = Self::btn_from_name(tok) {
                    if !seen[id] {
                        seen[id] = true;
                        target.push(id);
                    }
                }
            }
        }
        if !valid_any {
            self.reset();
            return;
        }
        self.preferred_side = [2; BTN_COUNT];
        for &id in &left {
            self.preferred_side[id] = 0;
        }
        for &id in &right {
            self.preferred_side[id] = 2;
        }
        self.left_order = left;
        self.right_order = right;
    }

    pub(crate) fn save(&self) -> String {
        let fmt = |v: &[usize]| -> String {
            v.iter().map(|&id| BTN_NAMES[id]).collect::<Vec<_>>().join(",")
        };
        format!("L:{};R:{}", fmt(&self.left_order), fmt(&self.right_order))
    }

    pub(crate) fn is_visible(&self, id: usize) -> bool {
        self.left_order.contains(&id) || self.right_order.contains(&id)
    }

    pub(crate) fn side(&self, id: usize) -> c_int {
        if self.left_order.contains(&id) {
            0
        } else if self.right_order.contains(&id) {
            2
        } else {
            self.preferred_side.get(id).copied().unwrap_or(2) as c_int
        }
    }

    pub(crate) fn order(&self, id: usize) -> c_int {
        if let Some(pos) = self.left_order.iter().position(|&x| x == id) {
            pos as c_int
        } else if let Some(pos) = self.right_order.iter().position(|&x| x == id) {
            pos as c_int
        } else {
            -1
        }
    }

    /// Hide/re-add stacks inward toward the center:
    /// - Left side: append to tail (immediately left of Braille map pair).
    /// - Right side: insert at index 0 (closest to center).
    pub(crate) fn toggle(&mut self, id: usize) {
        if id >= BTN_COUNT {
            return;
        }
        if let Some(pos) = self.left_order.iter().position(|&x| x == id) {
            self.preferred_side[id] = 0;
            self.left_order.remove(pos);
            return;
        }
        if let Some(pos) = self.right_order.iter().position(|&x| x == id) {
            self.preferred_side[id] = 2;
            self.right_order.remove(pos);
            return;
        }
        if self.preferred_side[id] == 0 {
            self.left_order.push(id);
        } else {
            self.right_order.insert(0, id);
        }
    }

    pub(crate) fn switch_side(&mut self, id: usize) {
        if id >= BTN_COUNT {
            return;
        }
        if let Some(pos) = self.left_order.iter().position(|&x| x == id) {
            self.left_order.remove(pos);
            self.preferred_side[id] = 2;
            self.right_order.insert(0, id); // inward on Right
        } else if let Some(pos) = self.right_order.iter().position(|&x| x == id) {
            self.right_order.remove(pos);
            self.preferred_side[id] = 0;
            self.left_order.push(id); // inward on Left
        } else {
            self.preferred_side[id] = if self.preferred_side[id] == 0 { 2 } else { 0 };
        }
    }

    pub(crate) fn layout(&self, items: &[BarItemIn], tcols: c_int) -> Vec<BarItemOut> {
        #[derive(Clone)]
        struct Working {
            item: BarItemIn,
            group: c_int,
            order_key: (u8, usize, usize),
            use_brief: bool,
            gone: bool,
        }
        let mut work: Vec<Working> = Vec::with_capacity(items.len());
        for (idx, &item) in items.iter().enumerate() {
            if item.btn_id >= 0 && (item.btn_id as usize) < BTN_COUNT {
                let bid = item.btn_id as usize;
                let Some(pos) = self
                    .left_order
                    .iter()
                    .position(|&x| x == bid)
                    .map(|p| (0, p))
                    .or_else(|| self.right_order.iter().position(|&x| x == bid).map(|p| (2, p)))
                else {
                    continue;
                };
                // Keep sub-items of one button (e.g. counters [tty] [run] [end]) together in order.
                work.push(Working {
                    item,
                    group: pos.0,
                    order_key: (1, pos.1, idx),
                    use_brief: false,
                    gone: false,
                });
            } else {
                // Anchors and dynamic items:
                // group 0 rank >= 99: ' ☰ ' at (0,0,idx) if payload == 0, Braille pair at (2,0,idx) if payload == 1.
                // group 1: centered terminals/hint.
                // group 2 payload == 99 (Shelf): inner-left of Right group (0,0,idx).
                let tier = if item.group == 0 {
                    if item.rank >= 99 && item.payload == 0 { 0 } else { 2 }
                } else if item.group == 2 && item.payload >= 98 {
                    0
                } else {
                    1
                };
                let sub = if item.group == 2 && item.payload == 99 {
                    0
                } else if item.group == 2 && item.payload == 98 {
                    1
                } else if item.group == 2 {
                    usize::MAX / 2 + idx
                } else {
                    idx
                };
                work.push(Working {
                    item,
                    group: item.group,
                    order_key: (tier, sub, idx),
                    use_brief: false,
                    gone: false,
                });
            }
        }
        work.sort_by_key(|w| (w.group, w.order_key));

        let width_of = |ws: &[Working]| -> c_int {
            let mut total = 2; // 1-col margin each end
            let mut last = -1;
            for w in ws {
                if w.gone {
                    continue;
                }
                total += if w.use_brief { w.item.brief_w } else { w.item.full_w };
                if last >= 0 {
                    total += if w.group == last { 1 } else { 3 };
                }
                last = w.group;
            }
            total
        };

        // Shorten low-rank labels (Move/Lock/Slide/Stats) first; drop rank-0
        // passive items (e.g. "Saved 36K") before shrinking Info/Cap/Records.
        for rank in 0..=12 {
            if width_of(&work) <= tcols {
                break;
            }
            if rank == 7 {
                for w in &mut work {
                    if w.item.rank == 0 && !w.gone {
                        w.gone = true;
                    }
                }
                if width_of(&work) <= tcols {
                    break;
                }
            }
            for idx in 0..work.len() {
                if width_of(&work) <= tcols {
                    break;
                }
                if work[idx].item.brief_rank == rank && work[idx].item.brief_w > 0 && !work[idx].use_brief {
                    work[idx].use_brief = true;
                }
            }
        }
        // Drop least-important items next; never drop rank >= 99 anchors (' ☰ ', Braille pair).
        for rank in 0..=12 {
            if width_of(&work) <= tcols {
                break;
            }
            for idx in (0..work.len()).rev() {
                if width_of(&work) <= tcols {
                    break;
                }
                if work[idx].item.rank == rank && work[idx].item.rank < 99 {
                    work[idx].gone = true;
                }
            }
        }

        let mut wl = 0;
        let mut wm = 0;
        let mut wr = 0;
        let (mut cl, mut cm, mut cr) = (0, 0, 0);
        for w in &work {
            if w.gone {
                continue;
            }
            let iw = if w.use_brief { w.item.brief_w } else { w.item.full_w };
            match w.group {
                0 => {
                    wl += iw + if cl > 0 { 1 } else { 0 };
                    cl += 1;
                }
                1 => {
                    wm += iw + if cm > 0 { 1 } else { 0 };
                    cm += 1;
                }
                _ => {
                    wr += iw + if cr > 0 { 1 } else { 0 };
                    cr += 1;
                }
            }
        }
        let xl = 1;
        let xr = (tcols - 1 - wr).max(xl + wl + if cl > 0 && cr > 0 { 2 } else { 0 });
        let mut xm = xl + wl + ((xr - (xl + wl)) - wm) / 2;
        if xm < xl + wl + if cl > 0 { 2 } else { 0 } {
            xm = xl + wl + if cl > 0 { 2 } else { 0 };
        }
        let mut cursor = [xl, xm, xr];
        let mut out = Vec::with_capacity(work.len());
        for w in work {
            if w.gone {
                continue;
            }
            let g = w.group.clamp(0, 2) as usize;
            let iw = if w.use_brief { w.item.brief_w } else { w.item.full_w };
            let x0 = cursor[g];
            out.push(BarItemOut {
                slot_index: w.item.slot_index,
                x0,
                x1: x0 + iw,
                group: w.group,
                action: w.item.action,
                payload: w.item.payload,
                use_brief: w.use_brief,
            });
            cursor[g] += iw + 1;
        }
        out
    }
}

pub fn btn_label_cstr(btn_id: c_int) -> *const c_char {
    BTN_LABELS.get(btn_id as usize).unwrap_or(&c"?").as_ptr()
}

#[no_mangle]
pub extern "C" fn bm_bar_open() -> *mut BmBar {
    Box::into_raw(Box::new(BmBar::new()))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_close(bar: *mut BmBar) {
    if !bar.is_null() {
        drop(Box::from_raw(bar));
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_load(bar: *mut BmBar, value: *const c_char) {
    if let Some(b) = bar.as_mut() {
        let s = if value.is_null() {
            ""
        } else {
            CStr::from_ptr(value).to_str().unwrap_or("")
        };
        b.load(s);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_save(bar: *const BmBar, out: *mut c_char, cap: usize) -> usize {
    let Some(b) = bar.as_ref() else {
        return 0;
    };
    let s = b.save();
    let bytes = s.as_bytes();
    if !out.is_null() && cap > 0 {
        let n = bytes.len().min(cap - 1);
        std::ptr::copy_nonoverlapping(bytes.as_ptr().cast::<c_char>(), out, n);
        *out.add(n) = 0;
    }
    bytes.len()
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_reset(bar: *mut BmBar) {
    if let Some(b) = bar.as_mut() {
        b.reset();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_visible(bar: *const BmBar, btn_id: c_int) -> bool {
    bar.as_ref().is_some_and(|b| b.is_visible(btn_id as usize))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_side(bar: *const BmBar, btn_id: c_int) -> c_int {
    bar.as_ref().map_or(2, |b| b.side(btn_id as usize))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_toggle(bar: *mut BmBar, btn_id: c_int) {
    if let Some(b) = bar.as_mut() {
        b.toggle(btn_id as usize);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_switch_side(bar: *mut BmBar, btn_id: c_int) {
    if let Some(b) = bar.as_mut() {
        b.switch_side(btn_id as usize);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_order(bar: *const BmBar, btn_id: c_int) -> c_int {
    bar.as_ref().map_or(-1, |b| b.order(btn_id as usize))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_layout(
    bar: *const BmBar,
    items: *const BarItemIn,
    count: usize,
    tcols: c_int,
    out: *mut BarItemOut,
    out_cap: usize,
) -> usize {
    let Some(b) = bar.as_ref() else {
        return 0;
    };
    if items.is_null() || out.is_null() || out_cap == 0 {
        return 0;
    }
    let slice_in = slice::from_raw_parts(items, count);
    let placed = b.layout(slice_in, tcols);
    let n = placed.len().min(out_cap);
    std::ptr::copy_nonoverlapping(placed.as_ptr(), out, n);
    n
}

#[cfg(test)]
#[path = "bar_tests.rs"]
mod tests;
