//! Stable per-cell `(x, y)` ledge snow caps with finite saturation & cascading fall-off
//! (`BM-123`), glaze/icicle storage, divider flow deflection, and upward-scroll column updrafts.
use crate::plan_exec::SubpixelSample;
use fluitty_scene_api::PlayableBounds;

pub const MAX_CAP_PX: f32 = 5.0;
pub const MAX_GLAZE_PX: f32 = 2.5;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug)]
pub struct Ledge {
    pub y_base: usize,
    pub accum: f32,
    pub glaze: f32,
    pub icicle: f32,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default)]
pub struct LedgeCaps {
    surf_w: usize,
    surf_h: usize,
    pub(crate) cols: Vec<Vec<Ledge>>,
}

impl LedgeCaps {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn resize(&mut self, surf_w: usize, surf_h: usize) {
        let old_w = self.surf_w.max(1);
        let old_h = self.surf_h.max(1);
        let mut next = vec![Vec::new(); surf_w];
        if !self.cols.is_empty() && surf_w > 0 && surf_h > 0 {
            for (x, slot) in next.iter_mut().enumerate() {
                let src_x = (x * old_w / surf_w).min(self.cols.len() - 1);
                for l in &self.cols[src_x] {
                    let ny = (l.y_base * surf_h / old_h).min(surf_h.saturating_sub(1));
                    if l.accum > 0.05 || l.glaze > 0.05 {
                        slot.push(Ledge {
                            y_base: ny,
                            accum: l.accum,
                            glaze: l.glaze,
                            icicle: l.icicle,
                        });
                    }
                }
            }
        }
        self.surf_w = surf_w;
        self.surf_h = surf_h;
        self.cols = next;
    }

    /// Synchronize ledge supports from row-major `mask` (`0`=air, `1`=text, `2`=divider)
    /// within `bounds`, preserving unchanged ledges and shedding ONLY removed/moved caps.
    pub fn sync_mask(
        &mut self,
        mask: &[u8],
        cols: usize,
        rows: usize,
        bounds: PlayableBounds,
        mut shed: impl FnMut(usize, usize, f64),
    ) {
        let sw = cols.saturating_mul(2);
        let sh = usize::from(bounds.ground_rows()).saturating_mul(4);
        if self.surf_w != sw || self.surf_h != sh {
            self.resize(sw, sh);
        }
        let r_lo = usize::from(bounds.row_start).max(1);
        let r_hi = usize::from(bounds.row_end).min(rows);
        for (x, list) in self.cols.iter_mut().take(sw).enumerate() {
            let c = x / 2;
            let mut at = 0usize;
            for row in r_lo..r_hi {
                let i = row * cols + c;
                if mask.get(i).copied().unwrap_or(0) == 0
                    || mask.get(i.saturating_sub(cols)).copied().unwrap_or(0) != 0
                {
                    continue;
                }
                let y = row * 4;
                while at < list.len() && list[at].y_base < y {
                    let old = list.remove(at);
                    if old.accum > 0.0 {
                        shed(x, old.y_base, f64::from(old.accum));
                    }
                }
                if !matches!(list.get(at), Some(l) if l.y_base == y) {
                    list.insert(
                        at,
                        Ledge {
                            y_base: y,
                            accum: 0.0,
                            glaze: 0.0,
                            icicle: 0.0,
                        },
                    );
                }
                at += 1;
            }
            for old in list.drain(at..) {
                if old.accum > 0.0 {
                    shed(x, old.y_base, f64::from(old.accum));
                }
            }
        }
    }

    /// Attempt to land a flake falling from `y0` to `y1` (in subpixels) on a ledge at `px`.
    /// Background flakes (`depth_u < 0.38`) bypass text ledges (parallax pass-through) and
    /// saturated ledges (`accum >= MAX_CAP_PX - 0.1`) cascade flakes past rather than
    /// creating a persistent empty corridor beneath top labels.
    pub fn try_land(&mut self, px: usize, y0: f64, y1: f64, depth_u: f64) -> bool {
        if depth_u < 0.38 || px >= self.cols.len() || y1 < y0 {
            return false;
        }
        let mut hit_base = None;
        for l in &mut self.cols[px] {
            let top = l.y_base as f64 - f64::from(l.accum);
            if y0 <= top + 1.0 && y1 >= top && top >= 1.0 {
                if l.accum >= MAX_CAP_PX - 0.1 {
                    // Saturated cap cascades incoming snow downward / off lip.
                    return false;
                }
                l.accum = (l.accum + 0.45).min(MAX_CAP_PX);
                hit_base = Some(l.y_base);
                break;
            }
        }
        if let Some(yb) = hit_base {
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

    pub fn deposit_glaze(&mut self, px: usize, amount: f32) {
        if let Some(list) = self.cols.get_mut(px) {
            if let Some(l) = list.first_mut() {
                l.glaze = (l.glaze + amount).min(MAX_GLAZE_PX);
                l.icicle = (l.icicle + amount * 0.5).min(3.0);
            }
        }
    }

    pub fn strip(&mut self, mut lift: impl FnMut(usize, usize, f64) -> bool) {
        for (x, list) in self.cols.iter_mut().enumerate() {
            for l in list {
                if l.accum > 0.0 && lift(x, l.y_base, f64::from(l.accum)) {
                    l.accum = 0.0;
                }
            }
        }
    }

    /// Shed snow caps resting on terminal row `row` across half-open `[col_start, col_end)`.
    pub fn shed_span(
        &mut self,
        row: u16,
        col_start: u16,
        col_end: u16,
        mut shed: impl FnMut(usize, usize, f64),
    ) {
        let y_target = usize::from(row).saturating_mul(4);
        let x0 = usize::from(col_start)
            .saturating_mul(2)
            .min(self.cols.len());
        let x1 = usize::from(col_end).saturating_mul(2).min(self.cols.len());
        for (x, list) in self.cols.iter_mut().enumerate().take(x1).skip(x0) {
            for l in list {
                if l.y_base == y_target && l.accum > 0.0 {
                    shed(x, l.y_base, f64::from(l.accum));
                    l.accum = 0.0;
                }
            }
        }
    }

    pub fn thaw(&mut self, dots: f32) -> f64 {
        let mut melted = 0.0f64;
        for l in self.cols.iter_mut().flatten() {
            let prev = l.accum;
            l.accum = (l.accum - dots).max(0.0);
            melted += f64::from(prev - l.accum);
            let prev_g = l.glaze;
            l.glaze = (l.glaze - dots * 0.5).max(0.0);
            l.icicle = (l.icicle - dots * 0.6).max(0.0);
            melted += f64::from(prev_g - l.glaze);
        }
        melted
    }

    pub fn total_mass(&self) -> f64 {
        self.cols.iter().flatten().map(|l| f64::from(l.accum)).sum()
    }

    pub fn total_glaze(&self) -> f64 {
        self.cols
            .iter()
            .flatten()
            .map(|l| f64::from(l.glaze + l.icicle * 0.5))
            .sum()
    }

    pub fn collect_samples(&self, w_px: u32, h_px: u32, out: &mut Vec<SubpixelSample>) {
        for (x, list) in self.cols.iter().enumerate() {
            let x_u = x as u32;
            if x_u >= w_px {
                continue;
            }
            for l in list {
                let h = (l.accum.ceil() as usize).min(l.y_base);
                for d in 0..h {
                    let y_u = (l.y_base - 1 - d) as u32;
                    if y_u < h_px {
                        out.push(SubpixelSample {
                            x_px: x_u,
                            y_px: y_u,
                            rgb: if d + 1 == h {
                                [244, 249, 255]
                            } else {
                                [194, 212, 234]
                            },
                            alpha: 245,
                        });
                    }
                }
                if l.glaze > 0.2 && l.y_base > 0 {
                    let y_u = (l.y_base - 1) as u32;
                    if y_u < h_px {
                        out.push(SubpixelSample {
                            x_px: x_u,
                            y_px: y_u,
                            rgb: [155, 224, 255],
                            alpha: 235,
                        });
                    }
                }
                let ic = l.icicle.floor() as usize;
                for d in 0..ic {
                    let y_u = (l.y_base + 4 + d) as u32;
                    if y_u < h_px {
                        out.push(SubpixelSample {
                            x_px: x_u,
                            y_px: y_u,
                            rgb: [175, 235, 255],
                            alpha: 225,
                        });
                    }
                }
            }
        }
    }
}

pub use fluitty_core::flow::WorkspaceFlow;
