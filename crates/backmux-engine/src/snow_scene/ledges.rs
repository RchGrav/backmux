//! Terminal text/box ledge detection and rounded snow-cap accumulation.
//!
//! Scans occupied non-space cells in `VtGrid` whose cell directly above is empty
//! (excluding the bottom HUD row) and lets falling flakes settle as soft snow
//! caps up to ~1.5 terminal cells tall.
use crate::pixel_art::PixelSurface;
use crate::vt::{Rgb, VtGrid};

const MAX_CAP_PX: f32 = 6.0;
const CELL_PX_W: usize = 2;
const CELL_PX_H: usize = 4;

#[derive(Clone, Copy, Debug)]
struct Ledge {
    /// Surface Y coordinate of the top edge of the occupied terminal cell.
    y_base: usize,
    /// Accumulated snow thickness in surface pixels (`0.0..=MAX_CAP_PX`).
    accum: f32,
}

pub struct LedgeCaps {
    surf_w: usize,
    surf_h: usize,
    /// Per surface-X column sorted list of ledges (ascending `y_base`).
    cols: Vec<Vec<Ledge>>,
    prev_px: Vec<(usize, usize)>,
    last_hash: u64,
    needs_scan: bool,
}

impl Default for LedgeCaps {
    fn default() -> Self {
        Self::new()
    }
}

impl LedgeCaps {
    pub fn new() -> Self {
        Self {
            surf_w: 0,
            surf_h: 0,
            cols: Vec::new(),
            prev_px: Vec::with_capacity(1024),
            last_hash: 0,
            needs_scan: true,
        }
    }

    pub fn invalidate(&mut self) {
        self.needs_scan = true;
    }

    pub fn resize(&mut self, surf_w: usize, surf_h: usize) {
        let old_w = self.surf_w.max(1);
        let old_h = self.surf_h.max(1);
        let mut next_cols: Vec<Vec<Ledge>> = vec![Vec::new(); surf_w];
        if !self.cols.is_empty() && surf_w > 0 && surf_h > 0 {
            for (x, slot) in next_cols.iter_mut().enumerate() {
                let src_x = (x * old_w / surf_w).min(self.cols.len() - 1);
                for l in &self.cols[src_x] {
                    let ny = (l.y_base * surf_h / old_h).min(surf_h.saturating_sub(1));
                    if l.accum > 0.05 {
                        slot.push(Ledge {
                            y_base: ny,
                            accum: l.accum,
                        });
                    }
                }
            }
        }
        self.surf_w = surf_w;
        self.surf_h = surf_h;
        self.cols = next_cols;
        self.prev_px.clear();
        self.needs_scan = true;
    }

    /// Synchronize ledge positions with the current `VtGrid`.
    /// Preserves accumulated snow thickness wherever a ledge still sits at the same row.
    pub fn sync_vt(&mut self, vt: &VtGrid, surf_w: usize, surf_h: usize) {
        if self.surf_w != surf_w || self.surf_h != surf_h {
            self.resize(surf_w, surf_h);
        }
        let max_row = vt.rows().saturating_sub(1); // Skip bottom HUD row.
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for r in 0..max_row {
            for c in 0..vt.cols() {
                let occ = vt
                    .get(r, c)
                    .is_some_and(|cell| cell.ch != ' ' && cell.ch != '\0');
                if occ {
                    hash ^= ((r as u64) << 16) ^ (c as u64);
                    hash = hash.wrapping_mul(0x1000_0000_01b3);
                }
            }
        }
        if !self.needs_scan && hash == self.last_hash {
            return;
        }
        self.last_hash = hash;
        self.needs_scan = false;

        let cols = vt.cols();
        for x in 0..surf_w {
            let c = x / CELL_PX_W;
            if c >= cols {
                self.cols[x].clear();
                continue;
            }
            let old = std::mem::take(&mut self.cols[x]);
            let mut next = Vec::with_capacity(old.len().max(4));
            for r in 1..max_row {
                let y_base = r * CELL_PX_H;
                if y_base >= surf_h || y_base == 0 {
                    continue;
                }
                let here = vt
                    .get(r, c)
                    .is_some_and(|cell| cell.ch != ' ' && cell.ch != '\0');
                let above = vt
                    .get(r - 1, c)
                    .is_some_and(|cell| cell.ch != ' ' && cell.ch != '\0');
                if here && !above {
                    let prev_accum = old
                        .iter()
                        .find(|l| l.y_base == y_base)
                        .map_or(0.0, |l| l.accum);
                    next.push(Ledge {
                        y_base,
                        accum: prev_accum,
                    });
                }
            }
            self.cols[x] = next;
        }
    }

    pub(super) fn sync_mask(
        &mut self,
        mask: &[u8],
        cols: usize,
        rows: usize,
        mut shed: impl FnMut(usize, usize, f64),
    ) {
        for (x, list) in self.cols.iter_mut().take(cols * 2).enumerate() {
            let c = x / 2;
            let mut at = 0;
            for row in 1..rows {
                let i = row * cols + c;
                if mask[i] == 0 || mask[i - cols] != 0 {
                    continue;
                }
                let y = row * 4;
                while at < list.len() && list[at].y_base < y {
                    let old = list.remove(at);
                    if old.accum > 0. {
                        shed(x, old.y_base, old.accum as f64);
                    }
                }
                if list.get(at).is_none_or(|l| l.y_base != y) {
                    list.insert(
                        at,
                        Ledge {
                            y_base: y,
                            accum: 0.,
                        },
                    );
                }
                at += 1;
            }
            for old in list.drain(at..) {
                if old.accum > 0. {
                    shed(x, old.y_base, old.accum as f64);
                }
            }
        }
    }

    pub(super) fn strip(&mut self, mut lift: impl FnMut(usize, usize, f64) -> bool) {
        for (x, list) in self.cols.iter_mut().enumerate() {
            for l in list {
                if l.accum > 0. && lift(x, l.y_base, l.accum as f64) {
                    l.accum = 0.;
                }
            }
        }
    }

    pub(super) fn thaw(&mut self, dots: f32) {
        for l in self.cols.iter_mut().flatten() {
            l.accum = (l.accum - dots).max(0.);
        }
    }

    pub(super) fn caps(&self, mut plot: impl FnMut(usize, usize, Rgb)) {
        for (x, list) in self.cols.iter().enumerate() {
            for l in list {
                let h = (l.accum.ceil() as usize).min(l.y_base);
                for d in 0..h {
                    plot(
                        x,
                        l.y_base - 1 - d,
                        if d + 1 == h {
                            Rgb::new(244, 249, 255)
                        } else {
                            Rgb::new(192, 210, 232)
                        },
                    );
                }
            }
        }
    }

    /// Check whether a flake falling from `y0` to `y1` (in surface px) hits a ledge at column `px`.
    /// Returns `true` if the flake landed and contributed to a snow cap.
    pub fn try_land(&mut self, px: usize, y0: f64, y1: f64) -> bool {
        if px >= self.cols.len() || y1 < y0 {
            return false;
        }
        let mut hit_base = None;
        for l in &mut self.cols[px] {
            let top = l.y_base as f64 - l.accum as f64;
            if y0 <= top + 1.0 && y1 >= top && top >= 1.0 {
                l.accum = (l.accum + 0.45).min(MAX_CAP_PX);
                hit_base = Some(l.y_base);
                break;
            }
        }
        if let Some(yb) = hit_base {
            // Soft pillow spillover to adjacent pixel columns on the same ledge.
            for nx in [
                px.saturating_sub(1),
                (px + 1).min(self.cols.len().saturating_sub(1)),
            ] {
                if nx == px {
                    continue;
                }
                if let Some(nl) = self.cols[nx].iter_mut().find(|l| l.y_base == yb) {
                    if nl.accum < MAX_CAP_PX {
                        nl.accum = (nl.accum + 0.14).min(MAX_CAP_PX);
                    }
                }
            }
            true
        } else {
            false
        }
    }

    /// Pre-seed light caps along ledges (used by interactive demo prewarm).
    pub fn prewarm(&mut self, amount: f32) {
        let amt = amount.clamp(0.0, MAX_CAP_PX);
        for (x, list) in self.cols.iter_mut().enumerate() {
            let wave = ((x as f32 * 0.27).sin() * 0.35 + 0.65).clamp(0.2, 1.0);
            for l in list.iter_mut() {
                l.accum = (l.accum + amt * wave).min(MAX_CAP_PX);
            }
        }
    }

    /// Total painted cap pixels currently held on terminal ledges.
    pub fn snow_pixels(&self) -> usize {
        self.cols
            .iter()
            .flat_map(|c| c.iter())
            .map(|l| l.accum.ceil() as usize)
            .sum()
    }

    /// Draw caps on a dedicated layer. The shared snowbank uses caps() instead.
    pub fn draw(&mut self, surface: &mut PixelSurface, sh: usize) {
        for (px, py) in self.prev_px.drain(..) {
            if px < surface.width() && py < surface.height() {
                surface.set(px, py, Rgb::BLACK, 0);
            }
        }
        let mut prev = std::mem::take(&mut self.prev_px);
        self.caps(|x, y, color| {
            if x < surface.width() && y < sh.min(surface.height()) {
                surface.set(x, y, color, 230);
                prev.push((x, y));
            }
        });
        self.prev_px = prev;
    }
}
