//! A standing sea. The shoreline follows the local surface, while the
//! fishing line, lure and wildlife use dot coordinates in the same pool.
mod camera;
mod castaway;
mod rescue;
use super::{Pool, FULL};
const SAND: u8 = 9;
const PALM: u8 = 10;
pub(super) const ANGLER: u8 = 11;
const LURE: u8 = 12;
const TRUNK: u8 = 13;
const ROD: u8 = 14;
const LINE: u8 = 16;

const ISLAND: [(&str, &[u8; 15]); 4] = [
    ("⠀⢀⠭⣦⡔⠢⠀⠀⠀⠀⠀⠀⠀⠀⠀", b".GGGGG........."),
    ("⠀⠠⠋⢸⠈⠱⠀⢻⣀⡠⠊⠉⢢⠀⠀", b".GGTGG.PPLLLL.."),
    ("⠀⠀⠀⠀⠣⡀⢈⠝⢄⠀⠀⠀⢸⠀⠀", b"....TTPPP...F.."),
    ("⠀⢀⣤⣲⣭⣉⣙⣋⣵⣢⣄⠀⢸⣠⠀", b".SSSSSSSSSS.FF."),
];

#[derive(Default)]
pub(super) struct Island {
    routine: castaway::Routine,
    pub(super) rescue: rescue::Rescue,
    anchor: usize,
    viewport: std::ops::Range<usize>,
    cast: u32,
    pub lure: Option<(f32, f32)>,
    tug: u32,
    nibble: u8,
    pull_side: f32,
    shoreline: f32,
    beach_row: i32,
    pub visitor: bool,
}

#[no_mangle]
pub(super) extern "C" fn bm_pool_ocean(pool: &mut Pool) {
    pool.ocean = Some(Island::default());
}

// Ocean has its own fictional weather sequence, independent of observations.
#[no_mangle]
pub(super) extern "C" fn bm_pool_squall(pool: &Pool) -> f32 {
    pool.ocean.as_ref().map_or(0., |o| o.rescue.rain())
}

#[no_mangle]
pub(super) extern "C" fn bm_pool_anchor(pool: &mut Pool, col: i32, left: i32, width: i32) {
    if let Some(island) = pool.ocean.as_mut() {
        island.anchor = col.max(0) as usize * 2;
        let x = left.max(0) as usize * 2;
        island.viewport = x..x + width.max(0) as usize * 2;
    }
}

impl Pool {
    pub(super) fn fill_sea(&mut self, solid: &[u8]) {
        let rows = self.h as f32 / 3.;
        self.first = self.h - rows.ceil() as usize;
        for i in self.first * self.w..self.depth.len() {
            if solid[i / 2] == 0 {
                self.depth[i] = if i / self.w == self.first {
                    (rows - (self.h - self.first - 1) as f32) * FULL
                } else {
                    FULL
                };
            }
        }
    }

    pub(super) fn swell(&mut self) {
        if self.w < 12 || self.first >= self.h || self.draining {
            return;
        }
        // Alternating pressure at the edge sends a swell across the basin
        // without adding water. A shorter secondary wave breaks the rhythm.
        let t = self.tick as f32;
        let force = 0.56 * (t * 0.044).sin() + 0.24 * (t * 0.097).sin();
        for i in 1..6 {
            self.add_impulse(self.w - i - 1, force * (6 - i) as f32 / 5.);
        }
    }

    pub(super) fn fishing_spot(&self) -> Option<(f32, f32)> {
        self.ocean.as_ref()?.lure
    }

    pub(super) fn island(&mut self, solid: &[u8]) {
        let Some(mut island) = self.ocean.take() else {
            return;
        };
        island.lure = None;
        self.actor = None;
        island.rescue.visible = false;
        if self.w >= 62 && self.h >= 13 {
            let x = if island.anchor > 0 {
                island.anchor.min(self.w - 28)
            } else {
                self.w / 5
            }
            .max(18)
                & !1;
            if let Some((sy, depth)) = self.surface_dot_y(solid, x) {
                if depth >= 9. && sy >= 20. {
                    island.paint(self, solid, x as i32, sy);
                }
            }
        }
        self.ocean = Some(island);
    }
}

impl Island {
    pub(super) fn outlet_penalty(&self, axis: usize, reach: usize) -> f32 {
        if self.viewport.is_empty() {
            return 0.;
        }
        if !self.viewport.contains(&axis) {
            return 500.;
        }
        let shore = axis.abs_diff(self.anchor);
        let margin = (axis - self.viewport.start).min(self.viewport.end - axis);
        // Allow for the island's half-width plus the water displaced by
        // the funnel. A narrow view can still drain with less clearance.
        let overlap = (14 + reach).saturating_sub(shore);
        (overlap * 2 + reach.saturating_sub(margin)) as f32
    }

    fn paint(&mut self, p: &mut Pool, solid: &[u8], x: i32, sy: f32) {
        if self.shoreline == 0. || (sy - self.shoreline).abs() > 4. {
            self.shoreline = sy;
        }
        self.shoreline += 0.08 * (sy - self.shoreline);
        let left = x - 14;
        // A passing crest wets the shore without lifting the entire palm.
        if (self.shoreline - (self.beach_row * 4) as f32).abs() > 3.5 {
            self.beach_row = (self.shoreline / 4.).round() as i32;
        }
        let top = self.beach_row * 4 - 16;
        // Keep the palette aligned to cells. Extend only the sand down
        // to the moving water where the surface falls between rows.
        for dx in 4..22 {
            if let Some((height, _)) = p.surface_dot_y(solid, (left + dx) as usize) {
                for dy in top + 16..(height.round() as i32).min(top + 20) {
                    if (dx + dy) % 3 != 0 {
                        p.plot_wfx(left + dx, dy, SAND, 202);
                    }
                }
            }
        }
        self.tug = self.tug.saturating_sub(1);
        let danger = p.draining || p.vortex.axis() != 0;
        let active = p.life_enabled && !danger;
        let rescue = self.rescue.advance(self.cast == 379, active, left);
        let resting = self.routine.advance(self.cast == 379, active && !rescue);
        let fishing = active && !resting && !rescue;
        self.cast = if fishing { (self.cast + 1) % 380 } else { 0 };
        if !fishing || self.cast < 52 || self.cast > 332 {
            self.nibble = 0;
        }
        self.nibble = self.nibble.saturating_sub(1);
        let pull = self.tug > 0 || (20..=28).contains(&self.nibble);
        let cast = self.cast as f32;
        let out = ((cast - 12.) / 40.).clamp(0., 1.);
        let reel = ((380. - cast) / 48.).min(1.);
        let length = out * reel;
        // The wrist leads the cast. The tip flexes behind it and then
        // springs forward. During retrieval the other hand works the reel.
        let lift = (1. - length) * 1.15;
        let grip = (
            left + 17 - i32::from(pull) - (2. * lift).round() as i32,
            top + 7 - (2. * lift).round() as i32,
        );
        let sway = ((p.tick as f32 * 0.048).sin() + p.wind * 2.).round() as i32;
        for (r, (row, palette)) in ISLAND.iter().enumerate() {
            for (c, cell) in row.chars().enumerate() {
                let part = palette[c];
                let kind = match part {
                    b'G' => PALM,
                    b'T' => TRUNK,
                    b'S' => SAND,
                    b'P' if p.life_enabled && !resting && !rescue => ANGLER,
                    b'L' if fishing => ROD,
                    b'F' if fishing => LINE,
                    _ => continue,
                };
                for (b, mask) in super::scene::DOT.iter().enumerate() {
                    if cell as u8 & mask == 0 {
                        continue;
                    }
                    let mut dx = (c * 2 + b % 2) as i32;
                    let dy = (r * 4 + b / 2) as i32;
                    match part {
                        b'S' if self.routine.hole(dx, dy) => continue,
                        b'G' if dy < 3 => dx += sway,
                        b'P' if dy <= 8 && dx >= 16 && dy >= 7 => continue,
                        b'P' if (pull || danger) && dy < 9 => dx -= 1,
                        b'L' => continue,
                        b'F' if length < 1. => continue,
                        _ => {}
                    }
                    p.plot_wfx(left + dx, top + dy, kind, 238);
                }
            }
        }
        if rescue {
            self.rescue.paint(p, solid, top);
            return;
        }
        if p.life_enabled {
            castaway::volleyball(p, left + 2, top + 8);
        }
        if resting {
            self.routine.beach(p, solid, left, top);
            return;
        }
        if !fishing {
            if p.life_enabled {
                for i in 1..=3 {
                    p.plot_wfx(left + 14 - i, top + 8 - i, ANGLER, 245);
                    p.plot_wfx(left + 14 + i, top + 8 - i, ANGLER, 245);
                }
            }
            return;
        }
        let shoulder = (left + 15 - i32::from(pull), top + 8);
        p.plot_wfx_line(
            shoulder.0 as f32,
            shoulder.1 as f32,
            grip.0 as f32,
            grip.1 as f32,
            ANGLER,
            245,
        );
        if reel < 1. {
            let a = cast * 0.58;
            p.plot_wfx(
                grip.0 + a.cos().round() as i32,
                grip.1 + 1 + a.sin().round() as i32,
                ANGLER,
                245,
            );
        }
        let tip = (
            grip.0 as f32 + lift.cos() * 8.,
            grip.1 as f32 - lift.sin() * 8.,
        );
        let flex = 3. + 2. * (out * std::f32::consts::PI).sin() - u8::from(pull) as f32 * 1.5;
        for j in 0..=12 {
            let u = j as f32 / 12.;
            let bend = flex * 4. * u * (1. - u);
            let dx = 8. * u * lift.cos() - bend * lift.sin();
            let dy = -8. * u * lift.sin() - bend * lift.cos();
            p.plot_wfx(
                grip.0 + dx.round() as i32,
                grip.1 + dy.round() as i32,
                ROD,
                210,
            );
        }
        let tx = (left + 25) as f32;
        let Some((surface, depth)) = p.surface_dot_y(solid, tx as usize) else {
            return;
        };
        let sub = (depth * 0.48).min(11.) + (p.tick as f32 * 0.07).sin();
        let mut end = (
            tip.0 + (tx - tip.0) * length + 16. * out * (1. - out),
            tip.1 + length * (surface + sub - tip.1) - 27. * out * (1. - out),
        );
        if self.nibble > 0 {
            let age = f32::from(36 - self.nibble);
            let twitch = (-0.087 * age).exp() * (age * 0.45).sin();
            end.0 += self.pull_side * 3.5 * twitch;
            end.1 += 2. * twitch;
        }
        let start = if length == 1. {
            (tx, (top + 15) as f32)
        } else {
            tip
        };
        let n = (end.0 - start.0).hypot(end.1 - start.1).ceil() as i32;
        for i in (0..n).step_by(2) {
            let f = i as f32 / n as f32;
            p.plot_wfx(
                (start.0 + (end.0 - start.0) * f) as i32,
                (start.1 + (end.1 - start.1) * f) as i32,
                LINE,
                100,
            );
        }
        p.plot_wfx(end.0 as i32, end.1 as i32, LURE, 255);
        p.plot_wfx(end.0 as i32 + 1, end.1 as i32, LURE, 255);
        if self.cast == 52 {
            p.disturb((surface / 4.) as usize, tx as usize / 2, 0.65, true);
        }
        if end.1 > surface && end.1 < surface + depth && length == 1. {
            self.lure = Some(end);
        }
    }

    // One fish at a time. The octopus can still pull the line away.
    pub(super) fn bite(&mut self, side: f32) -> bool {
        if self.nibble != 0 || self.visitor || !(82..280).contains(&self.cast) {
            return false;
        }
        self.nibble = 36;
        self.pull_side = side;
        true
    }

    pub(super) fn tug(&mut self) {
        self.nibble = 0;
        self.tug = 34;
        self.cast = 332;
        self.visitor = true;
    }
}

#[test]
fn island_color_map_covers_only_the_original_ink() {
    for (row, map) in ISLAND {
        assert_eq!(row.chars().count(), map.len());
        for (ch, key) in row.chars().zip(map) {
            assert_eq!(ch == '⠀', *key == b'.');
        }
    }
}

#[test]
fn a_minnow_approaches_the_hook_and_tugs_the_line_before_retreating() {
    use super::aquatic::Fish;
    let mut p = Pool::default();
    let mask = [0; 64 * 24];
    bm_pool_ocean(&mut p);
    for _ in 0..90 {
        p.step(128, 24, &mask);
    }
    let (x, y) = p.fishing_spot().unwrap();
    p.fish = vec![Fish {
        x: x - 5., y, dx: 1., speed: 0.25, cooldown: 60, ..Fish::default()
    }];
    let mut bit = false;
    let mut bent = false;
    for _ in 0..100 {
        p.step(128, 24, &mask);
        if p.ocean.as_ref().unwrap().nibble == 36 {
            assert!(!bit);
            assert!(p.fish[0].dx < 0.);
            assert!(p.bubbles.len() >= 2);
            bit = true;
        }
        if let Some((tip, _)) = p.fishing_spot() {
            bent |= (tip - x).abs() > 1.;
        }
    }
    assert!(bit && bent);
    assert_eq!(p.ocean.as_ref().unwrap().nibble, 0);
}

#[test]
fn ocean_funnel_stays_in_view_and_clear_of_the_island() {
    use super::outlet::Outlet;
    for left in [0, 18, 36] {
        let mut p = Pool::default();
        let mask = [0; 90 * 42];
        bm_pool_ocean(&mut p);
        bm_pool_anchor(&mut p, 45, left, 54);
        p.step(180, 42, &mask);
        let mut d = Outlet { left: 42, ..Outlet::default() };
        let mut spun = false;
        for _ in 0..90 {
            d = p.discharge(&mask, d);
            p.step(180, 42, &mask);
            let axis = p.vortex.axis();
            if axis > 0 {
                assert!((2 * left as usize..2 * (left as usize + 54)).contains(&axis));
                assert!(axis.abs_diff(90) >= 30, "funnel at {axis}");
                spun = true;
            }
        }
        assert!(spun);
    }
}
