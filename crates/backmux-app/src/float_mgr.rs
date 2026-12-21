//! Unified floating-window geometry, per-window Pin toggle, active-pane
//! obstruction dodging, and `Shelf (N)` popup state.
use libc::c_int;
use std::ffi::CStr;

pub const FLOAT_COUNT: usize = 8;

pub(crate) const FLOAT_LABELS: [&CStr; FLOAT_COUNT] = [
    c"Chat",
    c"Window Panel",
    c"Terminal zones",
    c"Zoom bar",
    c"Todo",
    c"Agents",
    c"Server",
    c"Launch Agent",
];

#[repr(C)]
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

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FloatEvent {
    None = 0,
    Took = 1,
    Closed = 2,
    Pinned = 3,
    Shelved = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grab {
    None,
    Move,
    Resize,
    Pin,
    Shelve,
    Close,
}

#[derive(Clone, Debug)]
pub(crate) struct FloatWin {
    pub(crate) open: bool,
    pub(crate) pinned: bool,
    pub(crate) shelved: bool,
    pub(crate) auto_shelved: bool,
    pub(crate) dodged: bool,
    placed: bool,
    pub(crate) ux: c_int,
    pub(crate) uy: c_int,
    pub(crate) uw: c_int,
    pub(crate) uh: c_int,
    pub(crate) x: c_int,
    pub(crate) y: c_int,
    w: c_int,
    h: c_int,
    pub(crate) ax: c_int,
    ay: c_int,
    aw: c_int,
    ah: c_int,
    fx: c_int,
    fy: c_int,
    fw: c_int,
    fh: c_int,
    pub(crate) moving: bool,
    pub(crate) move_start_ms: i64,
    min_w: c_int,
    min_h: c_int,
    grab: Grab,
    grab_dx: c_int,
    grab_dy: c_int,
    pub(crate) obstructed_pane: String,
}

impl Default for FloatWin {
    fn default() -> Self {
        Self {
            open: false,
            pinned: false,
            shelved: false,
            auto_shelved: false,
            dodged: false,
            placed: false,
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
            moving: false,
            move_start_ms: 0,
            min_w: 0,
            min_h: 0,
            grab: Grab::None,
            grab_dx: 0,
            grab_dy: 0,
            obstructed_pane: String::new(),
        }
    }
}

fn rects_overlap(a: (c_int, c_int, c_int, c_int), b: (c_int, c_int, c_int, c_int)) -> bool {
    !(a.0 >= b.0 + b.2 || a.0 + a.2 <= b.0 || a.1 >= b.1 + b.3 || a.1 + a.3 <= b.1)
}

fn clamp_rect(x: c_int, y: c_int, w: c_int, h: c_int, rows: c_int, cols: c_int) -> (c_int, c_int, c_int, c_int) {
    let fw = w.max(1).min(cols.max(1));
    let fh = h.max(1).min(rows.max(1));
    let fx = x.min((cols - fw).max(0)).max(0);
    let fy = y.min((rows - fh).max(0)).max(0);
    (fx, fy, fw, fh)
}

impl FloatWin {
    pub(crate) fn open_at(&mut self, x: c_int, y: c_int, w: c_int, h: c_int, min_w: c_int, min_h: c_int) {
        if !self.placed {
            self.ux = x;
            self.uy = y;
            self.uw = w;
            self.uh = h;
        }
        self.open = true;
        self.shelved = false;
        self.auto_shelved = false;
        self.dodged = false;
        self.moving = false;
        self.obstructed_pane.clear();
        self.min_w = min_w;
        self.min_h = min_h;
        self.grab = Grab::None;
        self.x = self.ux;
        self.y = self.uy;
        self.w = if self.uw > 0 { self.uw } else { w };
        self.h = if self.uh > 0 { self.uh } else { h };
    }

    fn target_rect(&self, rows: c_int, cols: c_int) -> (c_int, c_int, c_int, c_int) {
        let tw = if self.uw > 0 { self.uw } else { self.w };
        let th = if self.uh > 0 { self.uh } else { self.h };
        let (tx, ty) = if self.dodged { (self.ax, self.ay) } else { (self.ux, self.uy) };
        let (rw, rh) = if self.dodged && self.aw > 0 && self.ah > 0 {
            (self.aw, self.ah)
        } else {
            (tw, th)
        };
        clamp_rect(tx, ty, rw, rh, rows, cols)
    }

    fn fit(&mut self, w: c_int, h: c_int, rows: c_int, cols: c_int) {
        let tw = if self.uw > 0 && self.min_w > 0 { self.uw } else { w };
        let th = if self.uh > 0 && self.min_h > 0 { self.uh } else { h };
        let (tx, ty) = if self.dodged { (self.ax, self.ay) } else { (self.ux, self.uy) };
        let (rw, rh) = if self.dodged && self.aw > 0 && self.ah > 0 {
            (self.aw, self.ah)
        } else {
            (tw, th)
        };
        let (fx, fy, fw, fh) = clamp_rect(tx, ty, rw, rh, rows, cols);
        self.x = fx;
        self.y = fy;
        self.w = fw;
        self.h = fh;
    }

    pub(crate) fn part_at(&self, row: c_int, col: c_int) -> FloatPart {
        if !self.open || self.shelved {
            return FloatPart::None;
        }
        if row < self.y || row >= self.y + self.h || col < self.x || col >= self.x + self.w {
            return FloatPart::None;
        }
        if row > self.y {
            if self.min_w > 0 && self.min_h > 0 && row == self.y + self.h - 1 && col >= self.x + self.w - 2 {
                return FloatPart::Resize;
            }
            return FloatPart::Body;
        }
        if self.w >= 28 {
            if col >= self.x + self.w - 3 {
                FloatPart::Close
            } else if col >= self.x + self.w - 6 {
                FloatPart::Shelve
            } else if col >= self.x + self.w - 9 {
                FloatPart::Pin
            } else {
                FloatPart::Title
            }
        } else if self.w >= 16 {
            if col >= self.x + self.w - 2 {
                FloatPart::Close
            } else if col >= self.x + self.w - 4 {
                FloatPart::Shelve
            } else if col >= self.x + self.w - 6 {
                FloatPart::Pin
            } else {
                FloatPart::Title
            }
        } else if col >= self.x + self.w - 3 {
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
        self.moving = true;
        self.move_start_ms = now_ms;
    }

    pub(crate) fn pointer(&mut self, b: c_int, row: c_int, col: c_int, release: bool, rows: c_int, cols: c_int) -> FloatEvent {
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
                self.grab_dx = self.x + self.w - 1 - col;
                return FloatEvent::Took;
            }
            self.grab = match part {
                FloatPart::Close => Grab::Close,
                FloatPart::Shelve => Grab::Shelve,
                FloatPart::Pin => Grab::Pin,
                FloatPart::Title => Grab::Move,
                _ => return FloatEvent::None,
            };
            self.grab_dx = col - self.x;
            self.grab_dy = row - self.y;
            return FloatEvent::Took;
        }
        if motion && self.grab == Grab::Resize {
            let w = (col - self.x + 1 + self.grab_dx).max(self.min_w).min((cols - self.x).max(1));
            let h = (row - self.y + 1).max(self.min_h).min((rows - self.y).max(1));
            self.uw = w;
            self.uh = h;
            self.ux = self.x;
            self.uy = self.y;
            self.dodged = false;
            self.moving = false;
            self.placed = true;
            self.fit(w, h, rows, cols);
        } else if motion && self.grab == Grab::Move {
            let (fx, fy, fw, fh) = clamp_rect(col - self.grab_dx, row - self.grab_dy, self.w, self.h, rows, cols);
            self.ux = fx;
            self.uy = fy;
            self.x = fx;
            self.y = fy;
            self.w = fw;
            self.h = fh;
            self.dodged = false;
            self.moving = false;
            self.placed = true;
        } else if release {
            let part = self.part_at(row, col);
            let grab = self.grab;
            self.grab = Grab::None;
            return match grab {
                Grab::Close if part == FloatPart::Close => {
                    self.open = false;
                    self.shelved = false;
                    self.dodged = false;
                    self.moving = false;
                    self.obstructed_pane.clear();
                    FloatEvent::Closed
                }
                Grab::Pin if part == FloatPart::Pin => {
                    self.pinned = !self.pinned;
                    if self.pinned {
                        self.dodged = false;
                        self.moving = false;
                        self.obstructed_pane.clear();
                    }
                    FloatEvent::Pinned
                }
                Grab::Shelve if part == FloatPart::Shelve => {
                    self.shelved = true;
                    self.auto_shelved = false;
                    self.dodged = false;
                    self.moving = false;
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
    pub(crate) shelf_open: bool,
    pub(crate) shelf_anchor_x: c_int,
    pub(crate) shelf_sel: usize,
}

impl BmFloatMgr {
    pub(crate) fn new() -> Self {
        Self {
            wins: std::array::from_fn(|_| FloatWin::default()),
            shelf_open: false,
            shelf_anchor_x: 0,
            shelf_sel: 0,
        }
    }

    pub(crate) fn shelf_ids(&self) -> Vec<usize> {
        (0..FLOAT_COUNT)
            .filter(|&i| self.wins[i].open && self.wins[i].shelved)
            .collect()
    }

    pub(crate) fn on_pane_focus(
        &mut self,
        pane_id: &str,
        pane: (c_int, c_int, c_int, c_int),
        arows: c_int,
        tcols: c_int,
        now_ms: i64,
        active_float: u8,
    ) -> bool {
        let (pane_col, pane_row, pane_cols, pane_rows) = pane;
        let mut changed = false;
        for (idx, w) in self.wins.iter_mut().enumerate() {
            if !w.open || w.pinned || idx == active_float as usize {
                continue;
            }
            // Restore windows auto-dodged/auto-shelved for a different pane.
            if (w.dodged || w.auto_shelved) && !w.obstructed_pane.is_empty() && w.obstructed_pane != pane_id {
                if w.dodged {
                    w.begin_move(now_ms);
                    w.dodged = false;
                }
                if w.auto_shelved {
                    w.shelved = false;
                    w.auto_shelved = false;
                }
                w.obstructed_pane.clear();
                changed = true;
            }
            if w.shelved {
                continue;
            }
            let rw = if w.uw > 0 && w.min_w > 0 { w.uw } else { w.w };
            let rh = if w.uh > 0 && w.min_h > 0 { w.uh } else { w.h };
            let (ux, uy, uw, uh) = clamp_rect(w.ux, w.uy, rw, rh, arows, tcols);
            if !rects_overlap((ux, uy, uw, uh), pane) {
                continue;
            }
            // Search 4 corners + cardinal edges for a clear spot without shrinking.
            let max_x = (tcols - uw).max(0);
            let max_y = (arows - uh).max(0);
            let candidates = [
                (0, 0),
                (max_x, 0),
                (0, max_y),
                (max_x, max_y),
                (pane_col + pane_cols, uy),
                (pane_col - uw, uy),
                (ux, pane_row + pane_rows),
                (ux, pane_row - uh),
            ];
            let mut best: Option<(i64, c_int, c_int)> = None;
            for (cx, cy) in candidates {
                let (nx, ny, nw, nh) = clamp_rect(cx, cy, uw, uh, arows, tcols);
                if rects_overlap((nx, ny, nw, nh), pane) {
                    continue;
                }
                let d = i64::from(nx - ux).pow(2) + i64::from(ny - uy).pow(2);
                if best.is_none_or(|(bd, _, _)| d < bd) {
                    best = Some((d, nx, ny));
                }
            }
            if let Some((_, nx, ny)) = best {
                if !w.dodged || w.ax != nx || w.ay != ny {
                    w.begin_move(now_ms);
                    w.dodged = true;
                    w.ax = nx;
                    w.ay = ny;
                    w.aw = uw;
                    w.ah = uh;
                    w.obstructed_pane = pane_id.to_owned();
                    changed = true;
                }
            } else {
                w.shelved = true;
                w.auto_shelved = true;
                w.dodged = false;
                w.moving = false;
                w.obstructed_pane = pane_id.to_owned();
                changed = true;
            }
        }
        changed
    }
}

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
    id: c_int,
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
    min_w: c_int,
    min_h: c_int,
) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.open_at(x, y, w, h, min_w, min_h);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_close(mgr: *mut BmFloatMgr, id: c_int) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.open = false;
        win.shelved = false;
        win.auto_shelved = false;
        win.dodged = false;
        win.moving = false;
        win.grab = Grab::None;
        win.obstructed_pane.clear();
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_set_user_rect(
    mgr: *mut BmFloatMgr,
    id: c_int,
    x: c_int,
    y: c_int,
    w: c_int,
    h: c_int,
    min_w: c_int,
    min_h: c_int,
) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.ux = x;
        win.uy = y;
        win.uw = w;
        win.uh = h;
        win.min_w = min_w;
        win.min_h = min_h;
        win.placed = true;
        win.dodged = false;
        win.moving = false;
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_fit(mgr: *mut BmFloatMgr, id: c_int, w: c_int, h: c_int, rows: c_int, cols: c_int) {
    if let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) {
        win.fit(w, h, rows, cols);
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_step(
    mgr: *mut BmFloatMgr,
    id: c_int,
    now_ms: i64,
    motion_ms: f64,
    x: *mut c_int,
    y: *mut c_int,
    w: *mut c_int,
    h: *mut c_int,
) -> bool {
    let Some(win) = mgr.as_mut().and_then(|m| m.wins.get_mut(id as usize)) else {
        return false;
    };
    let (tx, ty, tw, th) = win.target_rect(i32::MAX / 2, i32::MAX / 2);
    let mut animating = false;
    if win.moving && motion_ms > 0.0 {
        let t = (now_ms - win.move_start_ms) as f64 / motion_ms;
        if t >= 1.0 {
            win.moving = false;
            win.x = tx;
            win.y = ty;
            win.w = tw;
            win.h = th;
        } else {
            let e = 1.0 - (1.0 - t.max(0.0)).powi(3);
            let lerp = |a: c_int, b: c_int| a + ((b - a) as f64 * e).round() as c_int;
            win.x = lerp(win.fx, tx);
            win.y = lerp(win.fy, ty);
            win.w = lerp(win.fw, tw);
            win.h = lerp(win.fh, th);
            animating = true;
        }
    } else {
        win.moving = false;
    }
    if !x.is_null() { *x = win.x; }
    if !y.is_null() { *y = win.y; }
    if !w.is_null() { *w = win.w; }
    if !h.is_null() { *h = win.h; }
    animating
}

#[no_mangle]
pub unsafe extern "C" fn bm_float_rect(
    mgr: *const BmFloatMgr,
    id: c_int,
    x: *mut c_int,
    y: *mut c_int,
    w: *mut c_int,
    h: *mut c_int,
) -> bool {
    let Some(win) = mgr.as_ref().and_then(|m| m.wins.get(id as usize)) else {
        return false;
    };
    if !win.open || win.shelved {
        return false;
    }
    if !x.is_null() { *x = win.x; }
    if !y.is_null() { *y = win.y; }
    if !w.is_null() { *w = win.w; }
    if !h.is_null() { *h = win.h; }
    true
}
