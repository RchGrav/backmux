//! An eight-dot swimmer. The jet propels the mantle first. At close
//! range the swimmer coasts through a half turn and reaches with its arms.
mod art;
use super::Pool;
use art::*;

const VIOLET: u8 = 8;
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    #[default]
    Watch,
    Chase,
    Flip,
    Catch,
    Tug,
    Burp,
    Escape,
    Follow,
}

#[derive(Default)]
pub(super) struct Octopus {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    heading: i32,
    action: Action,
    age: u32,
    lure: bool,
    rest: u32,
}

impl Pool {
    fn open_water(&self, solid: &[u8], x: f32, y: f32) -> bool {
        let left = x.round() as i32 - 4;
        let top = y.round() as i32 - 4;
        if left < 0 || top < 0 || left + 8 > self.w as i32 || top + 8 > (self.h * 4) as i32 {
            return false;
        }
        let left = left as usize;
        let top = top as usize;
        for row in top / 4..=(top + 7) / 4 {
            let i = row * self.w + left;
            let need = 4 - (top.saturating_sub(row * 4));
            for j in i..i + 8 {
                if solid[j / 2] != 0 || self.depth[j] + 0.01 < need as f32 {
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn step_octopus(&mut self, solid: &[u8]) {
        if self.w < 38 || self.h < 8 {
            self.octopus = None;
            return;
        }
        let mut o = if let Some(o) = self.octopus.take() {
            o
        } else {
            if self.draining {
                return;
            }
            let sea = self.ocean.is_some();
            // Storm visits are rare and require deeper water than Ocean.
            // Use the scene clock so spawning never changes the rain RNG.
            if sea && self.tick % 90 != 24 || !sea && (!self.tick.is_multiple_of(911) || !self.rng.is_multiple_of(4)) {
                return;
            }
            let mut found = None;
            for factor in [6, 5, 7, 4, 8, 3, 2] {
                let ix = self.w * factor / 10;
                if let Some((sy, col)) = self.surface_dot_y(solid, ix) {
                    let x = ix as f32;
                    let y = sy + col * 0.57;
                    if col >= if sea { 17. } else { 36. } && self.open_water(solid, x, y) {
                        found = Some(Octopus {
                            x,
                            y,
                            ..Default::default()
                        });
                        break;
                    }
                }
            }
            let Some(o) = found else {
                return;
            };
            o
        };
        if !self.open_water(solid, o.x, o.y) {
            return;
        }
        o.step(self, solid);
        o.draw(self);
        self.octopus = Some(o);
    }
}

impl Octopus {
    fn act(&mut self, a: Action) {
        self.action = a;
        self.age = 0;
    }

    fn face(&mut self, heading: i32) {
        let delta = (heading - self.heading + 12).rem_euclid(24) - 12;
        if self.age.is_multiple_of(2) {
            self.heading = (self.heading + delta.signum()).rem_euclid(24);
        }
    }

    fn step(&mut self, p: &mut Pool, solid: &[u8]) {
        self.age += 1;
        self.rest = self.rest.saturating_sub(1);
        let nearest = p
            .fish
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.x - self.x)
                    .hypot(a.y - self.y)
                    .total_cmp(&(b.x - self.x).hypot(b.y - self.y))
            })
            .map(|(i, f)| (i, f.x, f.y));
        let lure = p.fishing_spot();
        let axis = p.vortex.axis();
        if (p.draining || axis != 0) && self.action != Action::Escape {
            self.act(Action::Escape);
        }
        let swimmer = p.ocean.as_mut().and_then(|island| {
            let (x, surface) = island.rescue.pursuit?;
            if (x - self.x).abs() < 13. && self.y - surface < 12. {
                island.rescue.startled = true;
            }
            Some((x, surface))
        });
        if self.action != Action::Escape {
            if swimmer.is_some() && self.action != Action::Follow {
                self.act(Action::Follow);
            } else if swimmer.is_none() && self.action == Action::Follow {
                self.act(Action::Watch);
            }
        }
        self.vx *= 0.948;
        self.vy *= 0.948;
        match self.action {
            Action::Watch => {
                self.face(0);
                if self.age >= 60 && self.rest == 0 {
                    self.lure = lure.is_some() && p.ocean.as_ref().is_some_and(|o| !o.visitor);
                    if self.lure || nearest.is_some() {
                        self.act(Action::Chase);
                    }
                }
            }
            Action::Chase | Action::Flip => {
                let target = if self.lure {
                    lure
                } else {
                    nearest.map(|(_, x, y)| (x, y))
                };
                let Some((tx, ty)) = target else {
                    self.act(Action::Watch);
                    return;
                };
                let (dx, dy) = (tx - self.x, ty - self.y);
                let dist = dx.hypot(dy).max(0.01);
                let bearing = (dx.atan2(-dy) * 12. / std::f32::consts::PI).round() as i32;
                let flip = self.action == Action::Flip;
                self.face(bearing + if flip { 12 } else { 0 });
                // Short pulses followed by coasting. Brake as the arms approach.
                let thrust = if flip {
                    0.024
                } else if self.age % 30 < 9 {
                    0.119
                } else {
                    0.
                };
                self.vx += dx / dist * thrust;
                self.vy += dy / dist * thrust;
                if !flip && dist < 10. {
                    self.vx *= 0.42;
                    self.vy *= 0.42;
                    self.act(Action::Flip);
                } else if flip && self.age >= 22 && dist <= 4.6 {
                    let direction = self.heading as f32 * std::f32::consts::PI / 12.;
                    if -dx * direction.sin() + dy * direction.cos() > 0. {
                        if self.lure {
                            if let Some(o) = p.ocean.as_mut() {
                                o.tug();
                            }
                            self.act(Action::Tug);
                        } else if let Some((idx, _, _)) = nearest {
                            p.fish.remove(idx);
                            self.act(Action::Catch);
                        }
                        self.vx = 0.;
                        self.vy = 0.;
                    }
                } else if (flip && dist > 14.) || self.age > 360 {
                    self.rest = 60;
                    self.act(Action::Watch);
                }
            }
            Action::Tug | Action::Catch => {
                self.face(0);
                if self.age >= 60 {
                    if self.action == Action::Catch {
                        self.act(Action::Burp);
                    } else {
                        self.rest = 96;
                        self.act(Action::Watch);
                    }
                }
            }
            Action::Burp => {
                if matches!(self.age, 4 | 16) {
                    p.spawn_bubble(self.x, self.y - 3.);
                }
                if self.age > 48 {
                    self.rest = 205;
                    if let Some(o) = p.ocean.as_mut() {
                        o.visitor = false;
                    }
                    self.act(Action::Watch);
                }
            }
            Action::Follow => {
                let (tx, sy) = swimmer.unwrap_or((self.x, self.y));
                let dx = tx - self.x;
                let dy = sy + 7. + 1.5 * (self.age as f32 * 0.09).sin() - self.y;
                self.face((dx.atan2(-dy) * 12. / std::f32::consts::PI).round() as i32);
                self.vx += (dx * 0.004).clamp(-0.03, 0.03);
                self.vy += (dy * 0.005).clamp(-0.036, 0.036);
            }
            Action::Escape => {
                if !p.draining && axis == 0 {
                    self.act(Action::Watch);
                } else {
                    let dir = if self.x < axis as f32 { -1. } else { 1. };
                    self.face(if dir < 0. { 18 } else { 6 });
                    self.vx += dir * 0.038;
                    self.vy += 0.01;
                }
            }
        }
        let nx = self.x + self.vx;
        let ny = self.y + self.vy;
        if p.open_water(solid, nx, self.y) {
            self.x = nx;
        } else {
            self.vx *= -0.4;
        }
        if p.open_water(solid, self.x, ny) {
            self.y = ny;
        } else {
            self.vy *= -0.4;
        }
    }

    fn draw(&self, p: &mut Pool) {
        let i = (self.age / 5) as usize % 6;
        let h = self.heading as usize;
        let (frame, turns) = match self.action {
            Action::Tug | Action::Catch if self.age >= 12 => {
                let phase = ((self.age - 12) / 6) as usize;
                if self.action == Action::Tug {
                    (RAISE[phase.min(5)], 0)
                } else {
                    (CAPTURE[phase], h / 6)
                }
            }
            Action::Burp => (BURP[0], 0),
            Action::Watch if h == 0 => (
                match (self.age / 30) % 5 {
                    0 => LEFT[0],
                    1 => LEFT[i],
                    2 => RIGHT[i],
                    _ => FEEL[i],
                },
                0,
            ),
            Action::Chase | Action::Follow | Action::Escape if h.is_multiple_of(6) => {
                if h == 12 {
                    (DIVE[i], 0)
                } else {
                    (SWIM[i], h / 6)
                }
            }
            Action::Escape if self.age < 14 => (RAISE[i.min(5)], 0),
            _ => (TURN[h], 0),
        };
        let tone = if i == 2 { 255 } else { 205 };
        dots(frame, turns, |x, y| {
            p.plot_wfx(
                self.x.round() as i32 - 4 + x,
                self.y.round() as i32 - 4 + y,
                VIOLET,
                tone,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cast_tug_recast_then_hunt_and_release_bubbles() {
        let mut p = Pool::default();
        super::super::ocean::bm_pool_ocean(&mut p);
        let mask = [0; 78 * 25];
        let mut tug = false;
        let mut recast = false;
        let mut caught = false;
        let mut bubbles = 0;
        let mut volume = 0.;
        for tick in 0..1450 {
            p.step(156, 25, &mask);
            if tick == 0 {
                volume = p.volume();
            }
            assert!((volume - p.volume()).abs() < 0.001);
            if let Some(o) = &p.octopus {
                assert!(p.open_water(&mask, o.x, o.y));
                tug |= o.action == Action::Tug;
                recast |= tug && o.action == Action::Watch && p.fishing_spot().is_some();
                caught |= o.action == Action::Catch;
                if o.action == Action::Burp {
                    bubbles = bubbles.max(p.bubbles.len());
                }
            }
            if recast && caught && bubbles >= 2 {
                break;
            }
        }
        assert!(
            tug && recast && caught && bubbles >= 2,
            "tug={tug} recast={recast} caught={caught} bubbles={bubbles}"
        );
        p.life_enabled = false;
        p.step(156, 25, &mask);
        assert!(p.octopus.is_none() && p.fishing_spot().is_none() && !p.fx_kind.contains(&VIOLET));
    }

    #[test]
    fn storm_visitors_require_a_deep_unobstructed_pool() {
        let mut p = Pool::default();
        let mut mask = [0; 40 * 20];
        p.step(80, 20, &mask);
        for rows in [6, 14] {
            p.depth[(20 - rows) * 80..].fill(4.);
            p.first = 20 - rows;
            p.rng = 4;
            p.tick = 911;
            p.step_octopus(&mask);
            assert_eq!(p.octopus.is_some(), rows == 14);
        }
        mask.fill(1);
        p.step_octopus(&mask);
        assert!(p.octopus.is_none());
    }
}
