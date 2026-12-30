//! Bottom-bar layout engine, rank shortening/dropping, Left/Right Button
//! Manager with deterministic inward stacking, and `bar-layout` persistence.
use libc::c_char;
use std::ffi::CStr;
use std::slice;

pub const BTN_COUNT: usize = 20;
const CHAT: u8 = 1;
pub const BTN_WINDOWS: u8 = 16;
pub const BTN_ZONES: u8 = 17;
pub const BTN_NONE: u8 = 0xFF;
pub const BAR_F_BRIEF: u8 = 1 << 0;

pub(crate) const F_MENU_OPEN: u8 = 1 << 0;
pub(crate) const F_BTNS_OPEN: u8 = 1 << 1;
pub(crate) const F_PREFIX_OPEN: u8 = 1 << 2;

const BTN_NAMES: [&str; BTN_COUNT] = [
    "counters", "chat", "info", "records", "move", "lock", "slide", "equal",
    "help", "stats", "clock", "todo", "agents", "effects", "vault", "server",
    "windows", "zones", "weather", "drain",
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
    c"Windows panel (Braille)",
    c"Zone panel (Braille)",
    c"Weather",
    c"Drain (water scenes)",
];

/// Minimal default bottom bar: Menu anchor plus hideable Windows/Zone Braille maps.
/// Center stays strictly reserved for pinned quick-peek subquad zoom buttons.
const DEFAULT_LEFT: [u8; 2] = [BTN_WINDOWS, BTN_ZONES];
const DEFAULT_RIGHT: [u8; 0] = [];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BarItemIn {
    pub btn_id: u8,
    pub group: u8,
    pub rank: u8,
    pub brief_rank: u8,
    pub full_w: u16,
    pub brief_w: u16,
    pub action: u8,
    pub payload: u8,
    pub slot_index: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarItemOut {
    pub x0: u16,
    pub x1: u16,
    pub slot_index: u8,
    pub group: u8,
    pub action: u8,
    pub payload: u8,
    pub flags: u8,
}

const _: () = {
    assert!(core::mem::size_of::<BarItemIn>() == 12);
    assert!(core::mem::align_of::<BarItemIn>() == 2);
    assert!(core::mem::size_of::<BarItemOut>() == 10);
    assert!(core::mem::align_of::<BarItemOut>() == 2);
};

pub struct BmBar {
    pub(crate) auto_chat: bool,
    left_order: Vec<u8>,
    right_order: Vec<u8>,
    preferred_side: [u8; BTN_COUNT], // 0 = left, 2 = right
    pub(crate) flags: u8,
    pub(crate) menu_anchor_x: i16,
    pub(crate) menu_sel: u8,
    pub(crate) btns_sel: u8,
    pub(crate) prefix_sel: u8,
    pub(crate) prefix_cur: u8,
}

pub(crate) fn btn_enabled(id: u8) -> bool {
    let f = crate::features::compiled_features();
    match id {
        11 | 12 => (f & crate::features::BM_FEAT_AI) != 0,
        13 => (f & crate::features::BM_FEAT_FX) != 0,
        19 => false,
        15 => (f & crate::features::BM_FEAT_WEB) != 0,
        _ => (id as usize) < BTN_COUNT,
    }
}

impl BmBar {
    fn new() -> Self {
        let mut bar = Self {
            auto_chat: true,
            left_order: Vec::new(),
            right_order: Vec::new(),
            preferred_side: [2; BTN_COUNT],
            flags: 0,
            menu_anchor_x: 1,
            menu_sel: 0,
            btns_sel: 0,
            prefix_sel: 0,
            prefix_cur: 0,
        };
        bar.reset();
        bar
    }

    #[inline]
    pub(crate) fn has_flag(&self, flag: u8) -> bool {
        (self.flags & flag) != 0
    }

    #[inline]
    pub(crate) fn set_flag(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    pub(crate) fn reset(&mut self) {
        self.auto_chat = true;
        self.left_order = DEFAULT_LEFT.to_vec();
        self.right_order = DEFAULT_RIGHT.to_vec();
        self.preferred_side = [2; BTN_COUNT];
        for id in [0u8, 1, 2, 11, 12, 13, BTN_WINDOWS, BTN_ZONES] {
            self.preferred_side[id as usize] = 0;
        }
    }

    fn btn_from_name(name: &str) -> Option<u8> {
        BTN_NAMES.iter().position(|&n| n == name.trim()).map(|i| i as u8)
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
                    if btn_enabled(id) && !seen[id as usize] {
                        seen[id as usize] = true;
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
            self.preferred_side[id as usize] = 0;
        }
        for &id in &right {
            self.preferred_side[id as usize] = 2;
        }
        self.auto_chat = !seen[CHAT as usize] && !value.split(';').any(|p| p.trim() == "chat:off");
        if self.auto_chat { self.preferred_side[CHAT as usize] = 0; }
        self.left_order = left;
        self.right_order = right;
    }

    pub(crate) fn save(&self) -> String {
        let fmt = |v: &[u8]| -> String {
            v.iter().map(|&id| BTN_NAMES[id as usize]).collect::<Vec<_>>().join(",")
        };
        let hidden = if !self.auto_chat && !self.is_visible(CHAT) { ";chat:off" } else { "" };
        format!("L:{};R:{}{}", fmt(&self.left_order), fmt(&self.right_order), hidden)
    }

    pub(crate) fn is_visible(&self, id: u8) -> bool {
        btn_enabled(id) && (self.left_order.contains(&id) || self.right_order.contains(&id))
    }

    pub(crate) fn side(&self, id: u8) -> u8 {
        if self.left_order.contains(&id) {
            0
        } else if self.right_order.contains(&id) {
            2
        } else {
            self.preferred_side.get(id as usize).copied().unwrap_or(2)
        }
    }

    pub(crate) fn order(&self, id: u8) -> i8 {
        if let Some(pos) = self.left_order.iter().position(|&x| x == id) {
            pos as i8
        } else if let Some(pos) = self.right_order.iter().position(|&x| x == id) {
            pos as i8
        } else {
            -1
        }
    }

    fn insert_left(&mut self, id: u8) {
        if id == BTN_WINDOWS || id == BTN_ZONES {
            if id == BTN_WINDOWS {
                if let Some(zpos) = self.left_order.iter().position(|&x| x == BTN_ZONES) {
                    self.left_order.insert(zpos, id);
                    return;
                }
            }
            self.left_order.push(id);
            return;
        }
        let pos = self
            .left_order
            .iter()
            .position(|&x| x == BTN_WINDOWS || x == BTN_ZONES)
            .unwrap_or(self.left_order.len());
        self.left_order.insert(pos, id);
    }

    /// Hide/re-add stacks inward toward the center:
    /// - Left side: insert immediately before the Braille map pair (or at tail if hidden).
    /// - Right side: insert at index 0 (closest to center).
    pub(crate) fn toggle(&mut self, id: u8) {
        if !btn_enabled(id) {
            return;
        }
        // Chat cycles through automatic, always shown and hidden.
        if id == CHAT {
            if !self.auto_chat && !self.is_visible(id) {
                self.auto_chat = true;
                self.preferred_side[id as usize] = 0;
                return;
            }
            self.auto_chat = false;
        }
        if let Some(pos) = self.left_order.iter().position(|&x| x == id) {
            self.preferred_side[id as usize] = 0;
            self.left_order.remove(pos);
            return;
        }
        if let Some(pos) = self.right_order.iter().position(|&x| x == id) {
            self.preferred_side[id as usize] = 2;
            self.right_order.remove(pos);
            return;
        }
        if self.preferred_side[id as usize] == 0 {
            self.insert_left(id);
        } else {
            self.right_order.insert(0, id);
        }
    }

    pub(crate) fn switch_side(&mut self, id: u8) {
        if !btn_enabled(id) {
            return;
        }
        if let Some(pos) = self.left_order.iter().position(|&x| x == id) {
            self.left_order.remove(pos);
            self.preferred_side[id as usize] = 2;
            self.right_order.insert(0, id);
        } else if let Some(pos) = self.right_order.iter().position(|&x| x == id) {
            self.right_order.remove(pos);
            self.preferred_side[id as usize] = 0;
            self.insert_left(id);
        } else {
            if id == CHAT && self.auto_chat { self.toggle(id); self.switch_side(id); return; }
            self.preferred_side[id as usize] = if self.preferred_side[id as usize] == 0 { 2 } else { 0 };
        }
    }

    pub(crate) fn layout(&self, items: &[BarItemIn], tcols: u16) -> Vec<BarItemOut> {
        #[derive(Clone)]
        struct Working {
            item: BarItemIn,
            group: u8,
            order_key: (u8, usize, usize),
            flags: u8, // bit 0: use_brief, bit 1: gone
        }
        const W_BRIEF: u8 = 1 << 0;
        const W_GONE: u8 = 1 << 1;

        let mut work: Vec<Working> = Vec::with_capacity(items.len());
        for (idx, &item) in items.iter().enumerate() {
            if item.btn_id != BTN_NONE && (item.btn_id as usize) < BTN_COUNT {
                let bid = item.btn_id;
                let Some(pos) = self
                    .left_order
                    .iter()
                    .position(|&x| x == bid)
                    .map(|p| (0u8, p))
                    .or_else(|| self.right_order.iter().position(|&x| x == bid).map(|p| (2u8, p)))
                    .or_else(|| (bid == CHAT && self.auto_chat && item.payload == 1).then_some((0, 0)))
                else {
                    continue;
                };
                let tier = if pos.0 == 0 && bid == 19 {
                    3 // Keep the drain outlet beyond the maps.
                } else if pos.0 == 0 && (bid == BTN_WINDOWS || bid == BTN_ZONES) {
                    2
                } else {
                    1
                };
                work.push(Working {
                    item,
                    group: pos.0,
                    order_key: (tier, pos.1, idx),
                    flags: 0,
                });
            } else {
                let tier = if item.group == 0 {
                    if item.rank >= 99 && item.payload == 0 { 0 } else { 3 }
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
                    flags: 0,
                });
            }
        }
        work.sort_by_key(|w| (w.group, w.order_key));

        let width_of = |ws: &[Working]| -> i32 {
            let mut total = 2i32;
            let mut last: Option<u8> = None;
            for w in ws {
                if (w.flags & W_GONE) != 0 {
                    continue;
                }
                let iw = if (w.flags & W_BRIEF) != 0 { w.item.brief_w } else { w.item.full_w };
                total += i32::from(iw);
                if let Some(lg) = last {
                    total += if w.group == lg { 1 } else { 3 };
                }
                last = Some(w.group);
            }
            total
        };

        let target = i32::from(tcols);
        for rank in 0u8..=12 {
            if width_of(&work) <= target {
                break;
            }
            if rank == 7 {
                for w in &mut work {
                    if w.item.rank == 0 && (w.flags & W_GONE) == 0 {
                        w.flags |= W_GONE;
                    }
                }
                if width_of(&work) <= target {
                    break;
                }
            }
            for idx in 0..work.len() {
                if width_of(&work) <= target {
                    break;
                }
                if work[idx].item.brief_rank == rank
                    && work[idx].item.brief_w > 0
                    && (work[idx].flags & W_BRIEF) == 0
                {
                    work[idx].flags |= W_BRIEF;
                }
            }
        }
        for rank in 0u8..=12 {
            if width_of(&work) <= target {
                break;
            }
            for idx in (0..work.len()).rev() {
                if width_of(&work) <= target {
                    break;
                }
                if work[idx].item.rank == rank && work[idx].item.rank < 99 {
                    work[idx].flags |= W_GONE;
                }
            }
        }

        let (mut wl, mut wm, mut wr) = (0i32, 0i32, 0i32);
        let (mut cl, mut cm, mut cr) = (0u16, 0u16, 0u16);
        for w in &work {
            if (w.flags & W_GONE) != 0 {
                continue;
            }
            let iw = i32::from(if (w.flags & W_BRIEF) != 0 { w.item.brief_w } else { w.item.full_w });
            match w.group {
                0 => {
                    wl += iw + i32::from(cl > 0);
                    cl += 1;
                }
                1 => {
                    wm += iw + i32::from(cm > 0);
                    cm += 1;
                }
                _ => {
                    wr += iw + i32::from(cr > 0);
                    cr += 1;
                }
            }
        }
        let xl = 1i32;
        let xr = (target - 1 - wr).max(xl + wl + if cl > 0 && cr > 0 { 2 } else { 0 });
        let min_xm = xl + wl + if cl > 0 { 2 } else { 0 };
        let max_xm = (xr - wm - if cr > 0 { 2 } else { 0 }).max(min_xm);
        let xm = ((target - wm) / 2).clamp(min_xm, max_xm);
        let mut cursor = [xl, xm, xr];
        let mut out = Vec::with_capacity(work.len());
        for w in work {
            if (w.flags & W_GONE) != 0 {
                continue;
            }
            let g = w.group.min(2) as usize;
            let use_brief = (w.flags & W_BRIEF) != 0;
            let iw = i32::from(if use_brief { w.item.brief_w } else { w.item.full_w });
            let x0 = cursor[g].clamp(0, u16::MAX as i32) as u16;
            let x1 = cursor[g].saturating_add(iw).clamp(0, u16::MAX as i32) as u16;
            out.push(BarItemOut {
                x0,
                x1,
                slot_index: w.item.slot_index,
                group: w.group,
                action: w.item.action,
                payload: w.item.payload,
                flags: if use_brief { BAR_F_BRIEF } else { 0 },
            });
            cursor[g] += iw + 1;
        }
        out
    }
}

pub fn btn_label_cstr(btn_id: u8) -> *const c_char {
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
pub unsafe extern "C" fn bm_bar_btn_visible(bar: *const BmBar, btn_id: u8) -> bool {
    bar.as_ref().is_some_and(|b| b.is_visible(btn_id))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_side(bar: *const BmBar, btn_id: u8) -> u8 {
    bar.as_ref().map_or(2, |b| b.side(btn_id))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_toggle(bar: *mut BmBar, btn_id: u8) {
    if let Some(b) = bar.as_mut() {
        b.toggle(btn_id);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_switch_side(bar: *mut BmBar, btn_id: u8) {
    if let Some(b) = bar.as_mut() {
        b.switch_side(btn_id);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_btn_order(bar: *const BmBar, btn_id: u8) -> i8 {
    bar.as_ref().map_or(-1, |b| b.order(btn_id))
}

#[no_mangle]
pub unsafe extern "C" fn bm_bar_layout(
    bar: *const BmBar,
    items: *const BarItemIn,
    count: usize,
    tcols: u16,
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
