//! Unified floating-window geometry, per-window Pin toggle, active-pane
//! obstruction dodging, and `Shelf (N)` popup state.
use crate::fixed_id::FixedId;
use std::ffi::CStr;

pub const FLOAT_COUNT: usize = 9;
pub const FLOAT_NONE: u8 = 0xFF;

pub(crate) const F_OPEN: u8 = 1 << 0;
pub(crate) const F_PINNED: u8 = 1 << 1;
pub(crate) const F_SHELVED: u8 = 1 << 2;
pub(crate) const F_AUTO_SHELVED: u8 = 1 << 3;
pub(crate) const F_DODGED: u8 = 1 << 4;
pub(crate) const F_PLACED: u8 = 1 << 5;
pub(crate) const F_MOVING: u8 = 1 << 6;

pub(crate) const FLOAT_LABELS: [&CStr; FLOAT_COUNT] = [
    c"Chat",
    c"Window Panel",
    c"Terminal zones",
    c"Zoom bar",
    c"Todo",
    c"Agents",
    c"Server",
    c"Launch Agent",
    c"Records",
];

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatPart {
    None = 0,
    Title = 1,
    Pin = 2,
    Shelve = 3,
    Close = 4,
    Body = 5,
    Resize = 6,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatEvent {
    None = 0,
    Took = 1,
    Closed = 2,
    Pinned = 3,
    Shelved = 4,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Grab {
    None = 0,
    Move = 1,
    Resize = 2,
    Pin = 3,
    Shelve = 4,
    Close = 5,
}

#[derive(Clone, Debug)]
pub(crate) struct FloatWin {
    pub(crate) flags: u8,
    pub(crate) grab: Grab,
    pub(crate) ux: i16,
    pub(crate) uy: i16,
    pub(crate) uw: u16,
    pub(crate) uh: u16,
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) w: u16,
    pub(crate) h: u16,
    pub(crate) ax: i16,
    pub(crate) ay: i16,
    aw: u16,
    ah: u16,
    pub(crate) fx: i16,
    pub(crate) fy: i16,
    pub(crate) fw: u16,
    pub(crate) fh: u16,
    pub(crate) min_w: u16,
    pub(crate) min_h: u16,
    grab_dx: i16,
    grab_dy: i16,
    pub(crate) move_start_ms: i64,
    pub(crate) obstructed_pane: FixedId,
}

const _: () = {
    assert!(core::mem::size_of::<FloatPart>() == 1);
    assert!(core::mem::size_of::<FloatEvent>() == 1);
    assert!(core::mem::size_of::<Grab>() == 1);
    assert!(core::mem::size_of::<FloatWin>() <= 72);
};

impl Default for FloatWin {
    fn default() -> Self {
        Self {
            flags: 0,
            grab: Grab::None,
            ux: 0,
            uy: 0,
            uw: 0,
            uh: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            ax: 0,
            ay: 0,
            aw: 0,
            ah: 0,
            fx: 0,
            fy: 0,
            fw: 0,
            fh: 0,
            min_w: 0,
            min_h: 0,
            grab_dx: 0,
            grab_dy: 0,
            move_start_ms: 0,
            obstructed_pane: FixedId::EMPTY,
        }
    }
}

fn rects_overlap(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    !(a.0 >= b.0 + b.2 || a.0 + a.2 <= b.0 || a.1 >= b.1 + b.3 || a.1 + a.3 <= b.1)
}

fn clamp_rect(x: i32, y: i32, w: i32, h: i32, rows: i32, cols: i32) -> (i16, i16, u16, u16) {
    let max_c = cols.clamp(1, i16::MAX as i32);
    let max_r = rows.clamp(1, i16::MAX as i32);
    let fw = w.max(1).min(max_c);
    let fh = h.max(1).min(max_r);
    let fx = x.min((max_c - fw).max(0)).max(0);
    let fy = y.min((max_r - fh).max(0)).max(0);
    (fx as i16, fy as i16, fw as u16, fh as u16)
}

impl FloatWin {
    #[inline]
    pub(crate) fn has(&self, flag: u8) -> bool {
        (self.flags & flag) != 0
    }

    #[inline]
    pub(crate) fn set(&mut self, flag: u8, on: bool) {
        if on {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    pub(crate) fn open_at(&mut self, x: i16, y: i16, w: u16, h: u16, min_w: u16, min_h: u16) {
        if !self.has(F_PLACED) {
            self.ux = x;
            self.uy = y;
            self.uw = w;
            self.uh = h;
        }
        self.set(F_OPEN, true);
        self.set(F_SHELVED | F_AUTO_SHELVED | F_DODGED | F_MOVING, false);
        self.obstructed_pane.clear();
        self.min_w = min_w;
        self.min_h = min_h;
        self.grab = Grab::None;
        self.x = self.ux;
        self.y = self.uy;
        self.w = if self.uw > 0 { self.uw } else { w };
        self.h = if self.uh > 0 { self.uh } else { h };
    }

    pub(crate) fn target_rect(&self, rows: u16, cols: u16) -> (i16, i16, u16, u16) {
        let tw = if self.uw > 0 { self.uw } else { self.w };
        let th = if self.uh > 0 { self.uh } else { self.h };
        let dodged = self.has(F_DODGED);
        let (tx, ty) = if dodged { (self.ax, self.ay) } else { (self.ux, self.uy) };
        let (rw, rh) = if dodged && self.aw > 0 && self.ah > 0 {
            (self.aw, self.ah)
        } else {
            (tw, th)
        };
        clamp_rect(i32::from(tx), i32::from(ty), i32::from(rw), i32::from(rh), i32::from(rows), i32::from(cols))
    }

    pub(crate) fn fit(&mut self, w: u16, h: u16, rows: u16, cols: u16) {
        if self.has(F_MOVING) {
            return;
        }
        let tw = if self.uw > 0 && self.min_w > 0 { self.uw } else { w };
        let th = if self.uh > 0 && self.min_h > 0 { self.uh } else { h };
        let dodged = self.has(F_DODGED);
        let (tx, ty) = if dodged { (self.ax, self.ay) } else { (self.ux, self.uy) };
        let (rw, rh) = if dodged && self.aw > 0 && self.ah > 0 {
            (self.aw, self.ah)
        } else {
            (tw, th)
        };
        let (fx, fy, fw, fh) = clamp_rect(
            i32::from(tx),
            i32::from(ty),
            i32::from(rw),
            i32::from(rh),
            i32::from(rows),
            i32::from(cols),
        );
        self.x = fx;
        self.y = fy;
        self.w = fw;
        self.h = fh;
    }

    pub(crate) fn part_at(&self, row: i16, col: i16) -> FloatPart {
        if !self.has(F_OPEN) || self.has(F_SHELVED) {
            return FloatPart::None;
        }
        let r = i32::from(row);
        let c = i32::from(col);
        let x = i32::from(self.x);
        let y = i32::from(self.y);
        let w = i32::from(self.w);
        let h = i32::from(self.h);
        if r < y || r >= y + h || c < x || c >= x + w {
            return FloatPart::None;
        }
        if r > y {
            if self.min_w > 0 && self.min_h > 0 && r == y + h - 1 && c >= x + w - 2 {
                return FloatPart::Resize;
            }
            return FloatPart::Body;
        }
        if w >= 28 {
            if c >= x + w - 3 {
                FloatPart::Close
            } else if c >= x + w - 6 {
                FloatPart::Shelve
            } else if c >= x + w - 9 {
                FloatPart::Pin
            } else {
                FloatPart::Title
            }
        } else if w >= 16 {
            if c >= x + w - 2 {
                FloatPart::Close
            } else if c >= x + w - 4 {
                FloatPart::Shelve
            } else if c >= x + w - 6 {
                FloatPart::Pin
            } else {
                FloatPart::Title
            }
        } else if c >= x + w - 3 {
            FloatPart::Close
        } else {
            FloatPart::Title
        }
    }

    fn begin_move(&mut self, now_ms: i64) {
        self.fx = self.x;
        self.fy = self.y;
        self.fw = self.w;
        self.fh = self.h;
        self.set(F_MOVING, true);
        self.move_start_ms = now_ms;
    }

    pub(crate) fn pointer(
        &mut self,
        b: u8,
        row: i16,
        col: i16,
        release: bool,
        rows: u16,
        cols: u16,
    ) -> FloatEvent {
        let motion = (b & 32) != 0;
        let wheel = (b & 64) != 0;
        if wheel {
            return FloatEvent::None;
        }
        if self.grab == Grab::None {
            if motion || release {
                return FloatEvent::None;
            }
            let part = self.part_at(row, col);
            if part == FloatPart::Resize && (b & 3) == 0 {
                self.grab = Grab::Resize;
                self.grab_dx = self.x.saturating_add(self.w as i16).saturating_sub(1).saturating_sub(col);
                return FloatEvent::Took;
            }
            self.grab = match part {
                FloatPart::Close => Grab::Close,
                FloatPart::Shelve => Grab::Shelve,
                FloatPart::Pin => Grab::Pin,
                FloatPart::Title => Grab::Move,
                _ => return FloatEvent::None,
            };
            self.grab_dx = col.saturating_sub(self.x);
            self.grab_dy = row.saturating_sub(self.y);
            return FloatEvent::Took;
        }
        if motion && self.grab == Grab::Resize {
            let max_w = (i32::from(cols) - i32::from(self.x)).max(1);
            let max_h = (i32::from(rows) - i32::from(self.y)).max(1);
            let w = (i32::from(col) - i32::from(self.x) + 1 + i32::from(self.grab_dx))
                .max(i32::from(self.min_w))
                .min(max_w) as u16;
            let h = (i32::from(row) - i32::from(self.y) + 1)
                .max(i32::from(self.min_h))
                .min(max_h) as u16;
            self.uw = w;
            self.uh = h;
            self.ux = self.x;
            self.uy = self.y;
            self.set(F_DODGED | F_MOVING, false);
            self.set(F_PLACED, true);
            self.fit(w, h, rows, cols);
        } else if motion && self.grab == Grab::Move {
            let (fx, fy, fw, fh) = clamp_rect(
                i32::from(col) - i32::from(self.grab_dx),
                i32::from(row) - i32::from(self.grab_dy),
                i32::from(self.w),
                i32::from(self.h),
                i32::from(rows),
                i32::from(cols),
            );
            self.ux = fx;
            self.uy = fy;
            self.x = fx;
            self.y = fy;
            self.w = fw;
            self.h = fh;
            self.set(F_DODGED | F_MOVING, false);
            self.set(F_PLACED, true);
        } else if release {
            let part = self.part_at(row, col);
            let grab = self.grab;
            self.grab = Grab::None;
            return match grab {
                Grab::Close if part == FloatPart::Close => {
                    self.set(F_OPEN | F_SHELVED | F_DODGED | F_MOVING, false);
                    self.obstructed_pane.clear();
                    FloatEvent::Closed
                }
                Grab::Pin if part == FloatPart::Pin => {
                    let pinned = !self.has(F_PINNED);
                    self.set(F_PINNED, pinned);
                    if pinned {
                        self.set(F_DODGED | F_MOVING, false);
                        self.obstructed_pane.clear();
                    }
                    FloatEvent::Pinned
                }
                Grab::Shelve if part == FloatPart::Shelve => {
                    self.set(F_SHELVED, true);
                    self.set(F_AUTO_SHELVED | F_DODGED | F_MOVING, false);
                    FloatEvent::Shelved
                }
                _ => FloatEvent::Took,
            };
        }
        FloatEvent::Took
    }
}

pub struct BmFloatMgr {
    pub(crate) wins: [FloatWin; FLOAT_COUNT],
    pub(crate) shelf_anchor_x: i16,
    pub(crate) bar_row: u16,
    pub(crate) last_cols: u16,
    pub(crate) last_rows: u16,
    pub(crate) shelve_fx: Option<(i16, i16, u16, u16, i64)>,
    pub(crate) shelf_sel: u8,
    pub(crate) shelf_open: bool,
}

impl BmFloatMgr {
    pub(crate) fn new() -> Self {
        Self {
            wins: std::array::from_fn(|_| FloatWin::default()),
            shelf_anchor_x: 1,
            bar_row: 23,
            last_cols: 80,
            last_rows: 23,
            shelve_fx: None,
            shelf_sel: 0,
            shelf_open: false,
        }
    }

    pub(crate) fn shelf_ids(&self) -> Vec<u8> {
        (0..FLOAT_COUNT as u8)
            .filter(|&i| {
                let w = &self.wins[i as usize];
                w.has(F_OPEN) && w.has(F_SHELVED)
            })
            .collect()
    }

    pub(crate) fn on_pane_focus(
        &mut self,
        pane_id: &str,
        pane: (i16, i16, u16, u16),
        arows: u16,
        tcols: u16,
        now_ms: i64,
        active_float: u8,
    ) -> bool {
        let pane_i = (
            i32::from(pane.0),
            i32::from(pane.1),
            i32::from(pane.2),
            i32::from(pane.3),
        );
        let (pane_col, pane_row, pane_cols, pane_rows) = pane_i;
        let arows_i = i32::from(arows);
        let tcols_i = i32::from(tcols);
        self.last_rows = arows;
        self.last_cols = tcols;
        self.bar_row = arows;
        let mut changed = false;
        for (idx, w) in self.wins.iter_mut().enumerate() {
            if !w.has(F_OPEN) || w.has(F_PINNED) || idx == active_float as usize {
                continue;
            }
            if (w.has(F_DODGED) || w.has(F_AUTO_SHELVED))
                && !w.obstructed_pane.is_empty()
                && w.obstructed_pane != pane_id
            {
                if w.has(F_DODGED) {
                    w.begin_move(now_ms);
                    w.set(F_DODGED, false);
                }
                if w.has(F_AUTO_SHELVED) {
                    w.set(F_SHELVED | F_AUTO_SHELVED, false);
                }
                w.obstructed_pane.clear();
                changed = true;
            }
            if w.has(F_SHELVED) {
                continue;
            }
            let rw = if w.uw > 0 && w.min_w > 0 { w.uw } else { w.w };
            let rh = if w.uh > 0 && w.min_h > 0 { w.uh } else { w.h };
            let (ux, uy, uw, uh) =
                clamp_rect(i32::from(w.ux), i32::from(w.uy), i32::from(rw), i32::from(rh), arows_i, tcols_i);
            let (uxi, uyi, uwi, uhi) = (i32::from(ux), i32::from(uy), i32::from(uw), i32::from(uh));
            if !rects_overlap((uxi, uyi, uwi, uhi), pane_i) {
                continue;
            }
            let max_x = (tcols_i - uwi).max(0);
            let max_y = (arows_i - uhi).max(0);
            let single_pane = pane_cols >= tcols_i - 2 && pane_rows >= arows_i - 2;
            let candidates = [
                (max_x, 0),
                (0, 0),
                (max_x, max_y),
                (0, max_y),
                (pane_col + pane_cols, uyi),
                (pane_col - uwi, uyi),
                (uxi, pane_row + pane_rows),
                (uxi, pane_row - uhi),
            ];
            let mut best: Option<(i64, i16, i16)> = None;
            for (cx, cy) in candidates {
                let (nx, ny, nw, nh) = clamp_rect(cx, cy, uwi, uhi, arows_i, tcols_i);
                if rects_overlap((i32::from(nx), i32::from(ny), i32::from(nw), i32::from(nh)), pane_i) {
                    continue;
                }
                let d = i64::from(i32::from(nx) - uxi).pow(2) + i64::from(i32::from(ny) - uyi).pow(2);
                if best.is_none_or(|(bd, _, _)| d < bd) {
                    best = Some((d, nx, ny));
                }
            }
            if best.is_none() && single_pane {
                let (nx, ny, _, _) = clamp_rect(max_x, 0, uwi, uhi, arows_i, tcols_i);
                best = Some((0, nx, ny));
            }
            if let Some((_, nx, ny)) = best {
                if !w.has(F_DODGED) || w.ax != nx || w.ay != ny {
                    w.begin_move(now_ms);
                    w.set(F_DODGED, true);
                    w.ax = nx;
                    w.ay = ny;
                    w.aw = uw;
                    w.ah = uh;
                    w.obstructed_pane.set(pane_id);
                    changed = true;
                }
            } else {
                self.shelve_fx = Some((w.x, w.y, w.w, w.h, now_ms));
                w.set(F_SHELVED | F_AUTO_SHELVED, true);
                w.set(F_DODGED | F_MOVING, false);
                w.obstructed_pane.set(pane_id);
                changed = true;
            }
        }
        changed
    }
}
