//! Stateful ground and ledge inhabitants: habitat rules, rain-shelter and
//! elevated-perch geometry, and Braille sprite rendering (`visitors_step.rs`
//! advances per-tick movement).
use super::super::nws::Air;
use super::Scene;

pub(super) const CELL_SPARROW: u8 = 5;
pub(super) const CELL_CRICKET: u8 = 11;
pub(super) const CELL_CARDINAL: u8 = 12;
pub(super) const CELL_OWL: u8 = 13;
pub(super) const CELL_SNAIL: u8 = 14;

pub(super) const MAX_VISITORS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Species {
    #[default]
    None,
    Sparrow,
    Cricket,
    Cardinal,
    Owl,
    Snail,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Visitor {
    pub species: Species,
    pub x: f32,
    pub y: f32,
    pub vx: f32,
    pub vy: f32,
    pub dir: f32,
    pub target_x: f32,
    pub target_y: f32,
    pub airborne: bool,
    pub fled: bool,
    pub sheltered: bool,
    pub seeking_shelter: bool,
    pub timer: u16,
    pub stay_ticks: u16,
    pub chirp_ticks: u8,
    pub peck_ticks: u8,
}

impl Scene {
    pub(super) fn cell_solid(mask: &[u8], cols: usize, rows: usize, dot_x: f32, dot_y: f32) -> bool {
        if dot_x < 0. || dot_y < 0. {
            return true;
        }
        let col = (dot_x as usize) / 2;
        let row = (dot_y as usize) / 4;
        if col >= cols || row >= rows {
            return true;
        }
        !mask.is_empty() && mask[row * cols + col] != 0
    }

    /// Find the resting `dot_y` right on top of a text ledge or bottom floor at `dot_x`.
    pub(super) fn support_y(&self, mask: &[u8], dot_x: f32, near_y: f32) -> Option<f32> {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if cols == 0 || rows == 0 || dot_x < 2. || dot_x >= self.w as f32 - 2. {
            return None;
        }
        let col = (dot_x as usize) / 2;
        let start_row = ((near_y.max(0.) as usize) / 4).min(rows - 1);
        for r in start_row..rows {
            let blocked = !mask.is_empty() && mask[r * cols + col] != 0;
            if blocked {
                if r > 0 && (mask.is_empty() || mask[(r - 1) * cols + col] == 0) {
                    return Some((r * 4) as f32 - 1.0);
                }
                return None;
            }
        }
        if mask.is_empty() || mask[(rows - 1) * cols + col] == 0 {
            Some(self.h as f32 - 1.2)
        } else {
            None
        }
    }

    /// True if `(dot_x, dot_y)` has a solid text overhang roof somewhere above it.
    pub(super) fn has_overhead_roof(&self, mask: &[u8], dot_x: f32, dot_y: f32) -> bool {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if mask.is_empty() || cols == 0 || rows < 2 || dot_x < 2. || dot_y < 4. {
            return false;
        }
        let col = ((dot_x as usize) / 2).min(cols - 1);
        let row = ((dot_y as usize) / 4).min(rows - 1);
        (0..row).any(|rr| mask[rr * cols + col] != 0)
    }

    /// Find a dry perch underneath an overhanging text roof near `near_x`.
    pub(super) fn find_rain_shelter(&self, mask: &[u8], near_x: f32) -> Option<(f32, f32)> {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if mask.is_empty() || cols < 4 || rows < 3 {
            return None;
        }
        let center_col = ((near_x as usize) / 2).clamp(1, cols - 2);
        let mut best: Option<(i32, f32, f32)> = None;
        for col in 1..cols - 1 {
            let mut has_roof = false;
            let mut roof_row = 0;
            for r in 0..rows {
                if mask[r * cols + col] != 0 {
                    has_roof = true;
                    roof_row = r;
                    continue;
                }
                if !has_roof {
                    continue;
                }
                let supported = r + 1 == rows || mask[(r + 1) * cols + col] != 0;
                if supported {
                    let gap = (r - roof_row) as i32;
                    let dist = (col as i32 - center_col as i32).abs();
                    let score = 200 - dist * 3 - (gap - 1).min(12) * 6;
                    let px = (col * 2 + 1) as f32;
                    let py = if r + 1 == rows {
                        self.h as f32 - 1.2
                    } else {
                        ((r + 1) * 4) as f32 - 1.0
                    };
                    if best.is_none_or(|b| score > b.0) {
                        best = Some((score, px, py));
                    }
                    break;
                }
            }
        }
        best.map(|(_, x, y)| (x, y))
    }

    /// Find an elevated text ledge (not the bare bottom floor) for a night owl.
    pub(super) fn find_elevated_perch(&self, mask: &[u8], h_seed: u32) -> Option<(f32, f32)> {
        let (cols, rows) = (self.w / 2, self.h / 4);
        if mask.is_empty() || cols < 6 || rows < 5 {
            return None;
        }
        let max_perch_row = (rows * 3 / 4).max(2);
        let start_col = 2 + (h_seed as usize % (cols - 4));
        for dc in 0..cols - 4 {
            let col = 2 + (start_col - 2 + dc) % (cols - 4);
            for r in 2..max_perch_row {
                if mask[r * cols + col] != 0
                    && mask[(r - 1) * cols + col] == 0
                    && mask[(r - 2) * cols + col] == 0
                {
                    return Some(((col * 2 + 1) as f32, (r * 4) as f32 - 1.0));
                }
            }
        }
        None
    }

    pub(super) fn sparrow_fair(&self) -> bool {
        self.sky.daylight >= 0.48
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.6
            && matches!(self.sky.air, Air::Normal | Air::Haze)
    }

    pub(super) fn sparrow_rain_shelter(&self) -> bool {
        self.sky.daylight >= 0.34
            && (0.02..=0.88).contains(&self.sky.rain)
            && self.sky.snow == 0
            && !self.severe_weather()
    }

    pub(super) fn cricket_habitat(&self) -> bool {
        self.sky.daylight < 0.45
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.wind.abs() < 0.55
            && matches!(self.sky.air, Air::Normal | Air::Fog | Air::Haze | Air::Heat)
    }

    pub(super) fn cardinal_habitat(&self) -> bool {
        let cold = (self.sky.temp_known != 0 && self.sky.temp_c <= 3.0)
            || matches!(self.sky.air, Air::Cold | Air::Sleet);
        self.sky.daylight >= 0.38
            && self.sky.rain == 0.
            && (self.sky.snow != 0 || cold)
            && self.sky.wind.abs() < 0.65
            && !self.severe_weather()
    }

    pub(super) fn owl_habitat(&self) -> bool {
        self.sky.daylight < 0.24
            && self.sky.rain == 0.
            && self.sky.snow == 0
            && self.sky.cloud < 0.72
            && self.sky.wind.abs() < 0.48
            && !self.severe_weather()
    }

    pub(super) fn snail_habitat(&self) -> bool {
        !self.severe_weather()
            && self.sky.snow == 0
            && (matches!(self.sky.air, Air::Fog)
                || (0.005..=0.22).contains(&self.sky.rain)
                || (self.sky.cloud >= 0.68 && self.sky.wind.abs() < 0.35))
    }

    pub(super) fn draw_visitors(&mut self, mask: &[u8]) {
        let (cols, rows) = (self.w / 2, self.h / 4);
        let visitors = self.visitors;
        for v in visitors {
            if v.species == Species::None {
                continue;
            }
            let cx = v.x.round() as i32;
            let cy = v.y.round() as i32;
            if cx < 2 || cy < 2 || cx >= self.w as i32 - 2 || cy >= self.h as i32 {
                continue;
            }
            let (col, row) = (cx as usize / 2, cy as usize / 4);
            if col >= cols || row >= rows || (!mask.is_empty() && mask[row * cols + col] != 0) {
                continue;
            }
            let face = if v.dir >= 0. { 1 } else { -1 };
            match v.species {
                Species::Sparrow | Species::Cardinal => {
                    let kind = if v.species == Species::Cardinal {
                        CELL_CARDINAL
                    } else {
                        CELL_SPARROW
                    };
                    self.dot_kind(cx, cy, 215, kind);
                    if v.fled || v.airborne {
                        let wing = if (self.tick & 2) == 0 { -1 } else { 1 };
                        self.dot_kind(cx - face, cy + wing, 200, kind);
                        self.dot_kind(cx + face, cy - 1, 235, kind);
                    } else {
                        self.dot_kind(cx - face, cy - 1, 195, kind);
                        if v.peck_ticks > 0 {
                            self.dot_kind(cx + face, cy, 230, kind);
                        } else {
                            self.dot_kind(cx + face, cy - 1, 235, kind);
                            if v.species == Species::Cardinal && cy >= 3 {
                                self.dot_kind(cx + face, cy - 2, 250, kind);
                            }
                        }
                    }
                }
                Species::Cricket => {
                    let wing_lift = if v.chirp_ticks > 0 && (v.chirp_ticks & 2) != 0 { 1 } else { 0 };
                    self.dot_kind(cx, cy, 195, CELL_CRICKET);
                    self.dot_kind(cx - face, cy - 1 - wing_lift, 175, CELL_CRICKET);
                    self.dot_kind(cx + face, cy, 210, CELL_CRICKET);
                    if v.chirp_ticks > 0 {
                        let phase = 24_u8.saturating_sub(v.chirp_ticks);
                        let radius = 2 + (phase / 8) as i32;
                        let arc_y = cy - radius;
                        if arc_y >= 1 && !Self::cell_solid(mask, cols, rows, cx as f32, arc_y as f32) {
                            let tone = 165_u8.saturating_sub(phase * 4);
                            self.dot_kind(cx, arc_y, tone, CELL_CRICKET);
                            self.dot_kind(cx + face, arc_y + 1, tone.saturating_sub(25), CELL_CRICKET);
                        }
                    }
                }
                Species::Owl => {
                    if v.fled || v.airborne {
                        let flap = if (self.tick & 4) == 0 { -1 } else { 1 };
                        self.dot_kind(cx, cy, 225, CELL_OWL);
                        for d in 1..=2 {
                            self.dot_kind(cx - d, cy + flap * d, 200, CELL_OWL);
                            self.dot_kind(cx + d, cy + flap * d, 200, CELL_OWL);
                        }
                    } else {
                        self.dot_kind(cx, cy, 205, CELL_OWL);
                        self.dot_kind(cx + face, cy, 190, CELL_OWL);
                        let eye_tone = if v.peck_ticks > 0 { 145 } else { 250 };
                        self.dot_kind(cx, cy - 1, eye_tone, CELL_OWL);
                        self.dot_kind(cx + face, cy - 1, eye_tone, CELL_OWL);
                        if cy >= 3 && !Self::cell_solid(mask, cols, rows, cx as f32, (cy - 2) as f32) {
                            self.dot_kind(cx - 1, cy - 2, 180, CELL_OWL);
                            self.dot_kind(cx + 1, cy - 2, 180, CELL_OWL);
                        }
                    }
                }
                Species::Snail => {
                    self.dot_kind(cx, cy, 210, CELL_SNAIL);
                    self.dot_kind(cx - face, cy, 195, CELL_SNAIL);
                    self.dot_kind(cx, cy - 1, 220, CELL_SNAIL);
                    if v.chirp_ticks == 0 {
                        self.dot_kind(cx + face, cy, 185, CELL_SNAIL);
                        self.dot_kind(cx + face, cy - 1, 235, CELL_SNAIL);
                    }
                }
                Species::None => {}
            }
        }
    }
}
