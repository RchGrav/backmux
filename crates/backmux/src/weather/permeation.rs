//! Character-dependent glyph permeability, cupped menisci, hydrodynamic and
//! trapped-air cavitation micro-bubbles, and conserved water mass accounting.
use super::{FlowMode, Pool, FULL};

pub(crate) const GLYPH_OPEN: u8 = 0;
pub(crate) const GLYPH_TEXT: u8 = 1;
pub(crate) const GLYPH_SEALED: u8 = 2;
pub(crate) const GLYPH_SPARSE: u8 = 3;
pub(crate) const GLYPH_SLANT: u8 = 4;
pub(crate) const GLYPH_DENSE: u8 = 5;
pub(crate) const GLYPH_CUP: u8 = 6;
pub(crate) const GLYPH_CAVITY: u8 = 7;

const ATTR_REVERSE: u8 = 0x08;
const ATTR_CONCEAL: u8 = 0x40;

/// Classify a terminal cell's glyph geometry for falling-drop permeation,
/// hydrostatic puddle seepage, meniscus retention, and cavitation nucleation.
pub(crate) fn classify_glyph(ch: u32, attrs: u8, width: u8) -> u8 {
    if (attrs & ATTR_REVERSE) != 0 {
        return GLYPH_SEALED;
    }
    if width == 0 {
        return GLYPH_TEXT;
    }
    if ch == 0 || ch == b' ' as u32 || (attrs & ATTR_CONCEAL) != 0 {
        return GLYPH_OPEN;
    }
    // Box-drawing lines (U+2500..U+257F) and solid/quadrant blocks (U+2580..U+2590, U+2594..U+259F).
    if (0x2500..=0x2590).contains(&ch) || (0x2594..=0x259F).contains(&ch) {
        return GLYPH_SEALED;
    }
    // Unicode shade blocks by porosity: ░ (fast), ▒ (medium), ▓ (slow/dense).
    match ch {
        0x2591 => return GLYPH_SPARSE,
        0x2592 => return GLYPH_SLANT,
        0x2593 => return GLYPH_DENSE,
        _ => {}
    }
    // Sparse Braille patterns (1-3 raised dots) let most water slip between dots.
    if (0x2800..=0x28FF).contains(&ch) {
        let dots = (ch - 0x2800).count_ones();
        return match dots {
            0 => GLYPH_OPEN,
            1..=3 => GLYPH_SPARSE,
            4..=6 => GLYPH_TEXT,
            _ => GLYPH_DENSE,
        };
    }
    match ch {
        // Fine punctuation and thin horizontal ticks: highest permeability.
        0x2E | 0x2C | 0x27 | 0x60 | 0x2D | 0x3A | 0x3B | 0x7E | 0x5E | 0x5F | 0x00B7 | 0x00B0
        | 0x2022 => GLYPH_SPARSE,
        // Concave upward-cupped glyphs hold a small capillary meniscus before spilling.
        0x75 | 0x55 | 0x76 | 0x56 | 0x77 | 0x79 | 0x59 | 0x222A | 0x2228 => GLYPH_CUP,
        // Enclosed counter-space / pocket loops trap air and nucleate cavitation micro-bubbles!
        0x6F | 0x4F | 0x30 | 0x38 | 0x40 | 0x42 | 0x44 | 0x50 | 0x51 | 0x52 | 0x61 | 0x62
        | 0x64 | 0x65 | 0x67 | 0x70 | 0x71 | 0x36 | 0x39 => GLYPH_CAVITY,
        // Heavy multi-stroke characters impede permeation strongly.
        0x23 | 0x24 | 0x25 | 0x26 | 0x48 | 0x4B | 0x4D | 0x4E | 0x57 | 0x58 | 0x6D => GLYPH_DENSE,
        // Open vertical/diagonal strokes channel drops downward.
        0x2F | 0x5C | 0x7C | 0x21 | 0x69 | 0x6C | 0x31 | 0x28 | 0x29 | 0x5B | 0x5D | 0x7B
        | 0x7D | 0x3C | 0x3E | 0x2B | 0x3D | 0x2A | 0x3F | 0x63 | 0x66 | 0x6A | 0x6B | 0x72
        | 0x73 | 0x74 | 0x78 | 0x7A => GLYPH_SLANT,
        _ => GLYPH_TEXT,
    }
}

/// Probability that an airborne raindrop permeates directly through a glyph row
/// (slowed by viscous drag) rather than impacting and splashing on its top edge.
pub(crate) fn drop_permeation(glyph_class: u8) -> f32 {
    match glyph_class {
        GLYPH_OPEN => 1.0,
        GLYPH_SPARSE => 0.82,
        GLYPH_SLANT => 0.58,
        GLYPH_TEXT => 0.34,
        GLYPH_CAVITY => 0.24,
        GLYPH_CUP => 0.16,
        GLYPH_DENSE => 0.10,
        GLYPH_SEALED => 0.0,
        _ => 0.30,
    }
}

impl Pool {
    /// Total conserved liquid mass accounted for by this pool (in Braille dots):
    /// standing & parked water (`self.depth`) + cumulative drained + evaporated dots.
    pub(crate) fn accounted_water(&self) -> f64 {
        let in_pool: f64 = self.depth.iter().map(|&d| d as f64).sum();
        let active_parcels: f64 = self.parcels.iter().map(|p| p.volume as f64).sum();
        // Note: between steps (`after park_parcels`), parcel volumes are parked inside
        // `self.depth` (`p.slots`); any unparked leftover is tracked via `slots`.
        let unparked: f64 = self
            .parcels
            .iter()
            .map(|p| {
                let parked: f32 = p.slots.iter().map(|s| s.1).sum();
                (p.volume - parked).max(0.) as f64
            })
            .sum();
        let _ = active_parcels;
        in_pool + unparked + self.drained_dots + self.evaporated_dots
    }

    /// Head-driven Darcy seepage through character-classified glyphs.
    /// Sealed barriers (`GLYPH_SEALED == 2`) remain strictly watertight; cupped
    /// glyphs (`u v U V w y Y`) retain a capillary meniscus before overflowing.
    pub(super) fn seep_porous(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if self.first + 1 >= h {
            return;
        }
        let porous_mode = self.flow_mode == FlowMode::Porous;
        for x in 0..w {
            let mut head_above = 0_f32;
            for y in self.first..h {
                let i = y * w + x;
                let s = solid[i / 2];
                if s == GLYPH_OPEN {
                    let d = self.depth[i];
                    if d > 0.1 {
                        head_above += d;
                    } else {
                        head_above = 0.;
                    }
                    continue;
                }
                if s == GLYPH_SEALED || y == 0 || y + 1 >= h || head_above <= 0. {
                    head_above = 0.;
                    continue;
                }
                let src = i - w;
                if solid[src / 2] != GLYPH_OPEN || self.depth[src] <= 0.02 {
                    head_above = 0.;
                    continue;
                }
                // Cupped characters (`u`, `v`, `U`, `V`, `w`, `y`, `Y`) hold a small
                // concave meniscus (~1.8 dots) unless actively draining.
                let meniscus = if s == GLYPH_CUP && !self.draining {
                    1.8
                } else {
                    0.0
                };
                if self.depth[src] <= meniscus + 0.02 && head_above <= FULL {
                    head_above = 0.;
                    continue;
                }

                let rate = if self.draining {
                    match s {
                        GLYPH_SPARSE => 0.38,
                        GLYPH_SLANT => 0.30,
                        GLYPH_TEXT => 0.24,
                        GLYPH_CUP => 0.22,
                        GLYPH_CAVITY => 0.20,
                        GLYPH_DENSE => 0.13,
                        _ => 0.22,
                    }
                } else if porous_mode {
                    match s {
                        GLYPH_SPARSE => 0.26 + 0.018 * head_above,
                        GLYPH_SLANT => 0.17 + 0.015 * head_above,
                        GLYPH_TEXT => 0.085 + 0.012 * head_above,
                        GLYPH_CUP => 0.075 + 0.012 * (head_above - meniscus).max(0.),
                        GLYPH_CAVITY => 0.062 + 0.010 * head_above,
                        GLYPH_DENSE => 0.032 + 0.006 * head_above,
                        _ => 0.08 + 0.012 * head_above,
                    }
                } else {
                    // Zone / Pane containment with closed drain:
                    // - Standard text (`GLYPH_TEXT`) holds shallow puddles tight.
                    // - Fine punctuation (`GLYPH_SPARSE`) seeps above ~2.6 dots head.
                    // - Slanted channels (`GLYPH_SLANT`) seep above ~5.6 dots head.
                    // - Cupped/cavity/dense glyphs drip only under deep multi-row pressure.
                    match s {
                        GLYPH_SPARSE if head_above > 2.6 => 0.055 * (head_above - 2.6).min(6.),
                        GLYPH_SLANT if head_above > 5.6 => 0.038 * (head_above - 5.6).min(6.),
                        GLYPH_CUP if head_above > 7.5 => 0.025 * (head_above - 7.5).min(5.),
                        GLYPH_CAVITY if head_above > 9.0 => 0.020 * (head_above - 9.0).min(5.),
                        GLYPH_DENSE if head_above > 12.0 => 0.012 * (head_above - 12.0).min(4.),
                        _ => 0.,
                    }
                };
                if rate <= 0. {
                    head_above = 0.;
                    continue;
                }

                // Locate the open underside of this contiguous permeable glyph stack.
                let mut dst_y = y + 1;
                while dst_y < h {
                    let gs = solid[(dst_y * w + x) / 2];
                    if gs == GLYPH_OPEN || gs == GLYPH_SEALED {
                        break;
                    }
                    dst_y += 1;
                }
                if dst_y >= h || solid[(dst_y * w + x) / 2] != GLYPH_OPEN {
                    head_above = 0.;
                    continue;
                }
                let dst = dst_y * w + x;
                let avail = (self.depth[src] - meniscus).max(0.);
                let seep = avail.min(rate).min((FULL - self.depth[dst]).max(0.));
                if seep > 1e-4 {
                    self.depth[src] -= seep;
                    let air_below = dst_y + 1 < h
                        && solid[((dst_y + 1) * w + x) / 2] == GLYPH_OPEN
                        && self.depth[dst] < 0.15
                        && self.depth[dst + w] < 0.25;
                    if air_below && !self.draining {
                        self.spawn_drip(x, dst_y, seep);
                    } else {
                        self.depth[dst] += seep;
                        self.first = self.first.min(dst_y);
                        // Seeping into submerged water below an enclosed-loop glyph
                        // occasionally releases a trapped pocket bubble!
                        if s == GLYPH_CAVITY && self.depth[dst] >= 2.5 && (self.next_rand() & 7) == 0 {
                            self.spawn_bubble(x as f32 + 0.5, (dst_y * 4 + 1) as f32);
                        }
                    }
                }
                head_above = 0.;
            }
        }
    }

    /// Nucleate rising micro-bubbles from:
    /// 1. Newly submerged enclosed-loop glyphs (`GLYPH_CAVITY`: `o O 0 8 @ B D P Q R a b d e g p q 6 9`)
    ///    releasing trapped counter-space air pockets;
    /// 2. Hydrodynamic Venturi cavitation where high-speed surface waves, plunges,
    ///    or drain suction shear past submerged `GLYPH_CAVITY` loops or sharp corners.
    pub(super) fn step_cavitation(&mut self, solid: &[u8]) {
        let cols = self.w / 2;
        let h = self.h;
        let n = cols * h;
        if cols == 0 || h == 0 {
            return;
        }
        self.cavit_submerged.resize(n, 0);
        self.cavit_cd.resize(n, 0);

        for c in &mut self.cavit_cd {
            *c = c.saturating_sub(1);
        }
        if self.first >= h {
            self.cavit_submerged.fill(0);
            return;
        }

        let vortex_axis = self.vortex.axis();
        for y in self.first..h {
            for col in 0..cols {
                let ci = y * cols + col;
                let g = solid[ci];
                if g == GLYPH_OPEN {
                    self.cavit_submerged[ci] = 0;
                    continue;
                }
                // Check surrounding liquid submergence around `(col, y)`.
                let hx0 = col * 2;
                let above_wet = y > 0
                    && solid[ci - cols] == GLYPH_OPEN
                    && (self.depth[(y - 1) * self.w + hx0] + self.depth[(y - 1) * self.w + hx0 + 1])
                        > 1.2;
                let left_wet = col > 0
                    && solid[ci - 1] == GLYPH_OPEN
                    && self.depth[y * self.w + hx0 - 1] >= 2.8;
                let right_wet = col + 1 < cols
                    && solid[ci + 1] == GLYPH_OPEN
                    && self.depth[y * self.w + hx0 + 2] >= 2.8;
                let submerged = above_wet || (left_wet && right_wet);
                let was_submerged = self.cavit_submerged[ci] != 0;
                self.cavit_submerged[ci] = u8::from(submerged);

                if self.cavit_cd[ci] > 0 {
                    continue;
                }

                // 1. Trapped-air pocket release when an enclosed-loop glyph submerges!
                if g == GLYPH_CAVITY && submerged && !was_submerged {
                    let bx = hx0 as f32 + 1.0;
                    let by = (y * 4) as f32 - 0.5;
                    self.spawn_bubble(bx, by);
                    if above_wet {
                        self.spawn_bubble(bx + 0.6, by - 1.0);
                    }
                    self.cavit_cd[ci] = 55;
                    continue;
                }

                // 2. Hydrodynamic shear / Venturi cavitation in fast flow past loops or sharp corners!
                if !submerged && !left_wet && !right_wet {
                    continue;
                }
                let local_flow = self
                    .surface
                    .get(hx0)
                    .map_or(0., |s| s.flow.abs())
                    .max(self.surface.get(hx0 + 1).map_or(0., |s| s.flow.abs()));
                let plunge_shear = if y > 0 {
                    self.fall_speed[(y - 1) * self.w + hx0]
                        .max(self.fall_speed[(y - 1) * self.w + hx0 + 1])
                } else {
                    0.
                };
                let near_vortex = vortex_axis != 0 && hx0.abs_diff(vortex_axis) <= 10;
                let shear = local_flow + 0.55 * plunge_shear + if near_vortex { 0.65 } else { 0. };
                let threshold = if g == GLYPH_CAVITY { 0.72 } else { 1.18 };
                if shear >= threshold {
                    let emit_x = if left_wet && !right_wet {
                        hx0 as f32 - 0.5
                    } else if right_wet && !left_wet {
                        hx0 as f32 + 2.5
                    } else {
                        hx0 as f32 + 1.0
                    };
                    let emit_y = if above_wet {
                        (y * 4) as f32 - 0.6
                    } else {
                        (y * 4 + 2) as f32
                    };
                    self.spawn_bubble(emit_x, emit_y);
                    self.cavit_cd[ci] = if g == GLYPH_CAVITY { 36 } else { 58 };
                }
            }
        }
    }

    /// Couple outside temperature into standing pools: sub-freezing air forms
    /// crystalline surface rime (`WFX_ICE`) and damps waves; warming thaws rime;
    /// hot post-rain air gently evaporates thin surface films into `evaporated_dots`.
    pub(super) fn step_thermal(&mut self, solid: &[u8]) {
        let (w, h) = (self.w, self.h);
        if w == 0 || h == 0 {
            return;
        }
        let eff_temp = if self.temp_known {
            self.temp_c
        } else {
            match self.air {
                6 | 7 => -6.0, // Cold | Blizzard
                8 => -3.5,     // Ice
                9 => -0.8,     // Sleet
                5 => 36.0,     // Heat
                _ => 15.0,
            }
        };

        if eff_temp <= -0.5 {
            let target = ((-0.5 - eff_temp) / 7.5).clamp(0.12, 1.0);
            self.ice_cover += 0.045 * (target - self.ice_cover);
        } else {
            self.ice_cover *= if eff_temp > 2.0 { 0.88 } else { 0.95 };
            if self.ice_cover < 0.01 {
                self.ice_cover = 0.0;
            }
        }

        if self.ice_cover > 0.04 && self.first < h {
            let damp = 1.0 - 0.16 * self.ice_cover;
            for s in &mut self.surface {
                s.flow *= damp;
            }
            let thresh = (self.ice_cover * 235.0) as u32;
            let tone = (160.0 + 92.0 * self.ice_cover) as u8;
            for x in 0..w {
                for y in self.first..h {
                    let i = y * w + x;
                    if solid[i / 2] != GLYPH_OPEN {
                        continue;
                    }
                    let d = self.depth[i];
                    if d < 0.45 {
                        continue;
                    }
                    let hval = super::scene::hash((x as u32).wrapping_mul(73) ^ (y as u32).wrapping_mul(191));
                    if (hval & 255) <= thresh {
                        let dot_y = y * 4 + (4 - (d.round() as usize).clamp(1, 4));
                        self.plot_wfx(x as i32, dot_y as i32, super::waterfall::WFX_ICE, tone);
                    }
                    break;
                }
            }
        }

        if eff_temp >= 30.0 && !self.raining && self.first < h {
            let rate = ((eff_temp - 29.0) * 0.00022).clamp(0.0001, 0.003);
            for x in 0..w {
                for y in self.first..h {
                    let i = y * w + x;
                    if solid[i / 2] != GLYPH_OPEN || self.depth[i] <= 0.0 {
                        continue;
                    }
                    let evap = self.depth[i].min(rate);
                    self.depth[i] -= evap;
                    self.evaporated_dots += evap as f64;
                    break;
                }
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn bm_classify_glyph(ch: u32, attrs: u8, width: u8) -> u8 {
    classify_glyph(ch, attrs, width)
}

#[no_mangle]
pub extern "C" fn bm_glyph_drop_permeation(glyph_class: u8) -> f32 {
    drop_permeation(glyph_class)
}

#[no_mangle]
pub extern "C" fn bm_pool_accounted_water(pool: &Pool) -> f64 {
    pool.accounted_water()
}
