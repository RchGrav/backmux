//! The camera moves across one larger simulated sea. Track clear terminal
//! space around the island and waterline, never the position of an animal.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct View {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    anchor: i32,
}

#[derive(Default)]
pub struct Camera {
    size: (i32, i32),
    actor: Option<(i32, i32)>,
    target: (i32, i32),
    view: View,
    manual: bool,
    water_area: i64,
    rest: i32,
    next: i64,
    horizontal: i64,
    vertical: i64,
}

impl Camera {
    fn aim(&mut self, blocked: &[u8]) {
        let (w, h) = self.size;
        let pad = self.view.width - w;
        let k = (h / 9).min(6);
        let (ax, ay) = self
            .actor
            .unwrap_or((self.view.anchor, self.rest + h * 2 / 3 - 2));
        let score = |x: i32, y: i32| {
            let (cx, cy) = (ax - x, ay - y);
            // Reward uninterrupted space around the castaway. A distant
            // glyph matters less than one across his face or hands.
            let mut cost =
                (cx - w / 2).abs() + 5 * (y - self.rest).abs() + 9 * (cy - h * 2 / 3).max(0);
            if cx < 3 || cx >= w - 3 || cy < 2 || cy >= h - 2 {
                cost += 10000;
            }
            let mut nearest = 18;
            for r in (cy - 8).max(0)..(cy + 9).min(h) {
                let row = &blocked[r as usize * w as usize..][..w as usize];
                for col in (cx - 17).max(0)..(cx + 18).min(w) {
                    if row[col as usize] != 0 {
                        let radius = (cx - col).abs().max(2 * (cy - r).abs());
                        nearest = nearest.min(radius);
                        cost += if radius < 4 { 14 } else { 1 };
                    }
                }
            }
            cost - 3 * nearest
        };
        // Look for gaps wide enough for the island in the band around
        // the angler. Include the center of each gap as a candidate so
        // an uneven split can put him well outside the middle third.
        let mut best = i32::MAX;
        let mut target = self.target;
        for j in 0..=4 {
            let y = (self.rest - k + (2 * k * j) / 4).clamp(0, self.view.height - h);
            let cy = ay - y;
            let clear = |col: i32| {
                ((cy - 2).max(0)..(cy + 3).min(h)).all(|r| blocked[(r * w + col) as usize] == 0)
            };
            let mut consider = |x: i32, span: i32| {
                let mut cost = score(x, y) - span;
                if (x - self.target.0).abs() <= 2 && y == self.target.1 {
                    cost -= 6;
                }
                if cost < best {
                    best = cost;
                    target = (x, y);
                }
            };
            // Dense text may leave no unobstructed band.
            for i in 0..=12 {
                consider(pad * i / 12, 0);
            }
            let mut start = 0;
            for col in 0..=w {
                if col < w && clear(col) {
                    continue;
                }
                if col - start >= 10 {
                    consider((ax - (col + start) / 2).clamp(0, pad), col - start);
                }
                start = col + 1;
            }
        }
        self.target = target;
    }

    fn frame(&mut self, w: i32, h: i32, now: i64, blocked: &[u8], draining: bool) -> View {
        if self.size != (w, h) {
            let pad = if w >= 40 && h >= 13 {
                (w - 18).min(u16::MAX as i32 - w)
            } else {
                0
            };
            let k = if pad > 0 { (h / 9).min(6) } else { 0 };
            // Keep the same water mass after a resize. The simulated
            // seabed may be below the viewport when the walls close in.
            let width = w + pad;
            if self.water_area == 0 {
                self.water_area = i64::from(width) * i64::from(h + 3 * k);
            }
            let depth = ((self.water_area + 3 * i64::from(width) - 1) / (3 * i64::from(width)))
                .min(i64::from(4 * h)) as i32;
            let height = (h * 2 / 3 + 2 * k + depth).clamp(h, u16::MAX as i32);
            self.rest = (height - depth - h * 2 / 3).clamp(0, height - h);
            // Keep the framing through a resize. Recentring on every
            // drag fights the slow tracking motion and hides the swell.
            let old_pad = self.view.width - self.size.0;
            let x = if old_pad > 0 {
                (self.view.x * pad + old_pad / 2) / old_pad
            } else {
                pad / 2
            };
            self.size = (w, h);
            self.view = View {
                x,
                y: self.rest,
                width: w + pad,
                height,
                anchor: (w + pad) / 2,
            };
            self.target = (self.view.x, self.view.y);
            self.actor = None;
            self.next = 0;
            self.manual = false;
        }
        if draining {
            return self.view;
        }
        if !self.manual && now >= self.next {
            self.aim(blocked);
            self.next = now + 330;
        }
        if now >= self.horizontal && self.view.x != self.target.0 {
            self.view.x += (self.target.0 - self.view.x).signum();
            self.horizontal = now + if self.manual { 45 } else { 85 };
        }
        if now >= self.vertical && self.view.y != self.target.1 {
            self.view.y += (self.target.1 - self.view.y).signum();
            self.vertical = now + if self.manual { 90 } else { 380 };
        }
        self.view
    }
}

#[no_mangle]
pub extern "C" fn bm_camera_track(c: &mut Camera, pool: &super::Pool) {
    c.actor = pool.actor;
    if let Some(island) = &pool.ocean {
        let shore = (island.shoreline / 4.).round() as i32;
        if shore > 0 && !pool.draining {
            let desired = (shore - c.size.1 * 2 / 3).clamp(0, c.view.height - c.size.1);
            if desired.abs_diff(c.rest) > 1 {
                c.rest = desired;
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn bm_camera_create() -> *mut Camera {
    Box::into_raw(Box::default())
}

#[no_mangle]
pub unsafe extern "C" fn bm_camera_free(camera: *mut Camera) {
    if !camera.is_null() {
        drop(Box::from_raw(camera));
    }
}

#[no_mangle]
pub extern "C" fn bm_camera_pan(c: &mut Camera, dx: i32, dy: i32) {
    c.manual = dx != 0 || dy != 0;
    c.next = 0;
    c.target = (
        (c.view.x + dx * 4).clamp(0, c.view.width - c.size.0),
        (c.view.y + dy * 2).clamp(0, c.view.height - c.size.1),
    );
}

#[no_mangle]
pub unsafe extern "C" fn bm_camera_frame(
    c: &mut Camera,
    cols: i32,
    rows: i32,
    now: i64,
    occupied: *const u8,
    drain: bool,
) -> View {
    c.frame(
        cols,
        rows,
        now,
        std::slice::from_raw_parts(occupied, cols as usize * rows as usize),
        drain,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn narrow_view_keeps_headroom_without_changing_the_fill_volume() {
        let mut c = Camera::default();
        let cells = [0; 120 * 36];
        let v = c.frame(120, 36, 0, &cells, false);
        let narrow = c.frame(60, 18, 1, &cells, false);
        let fill = (v.width * v.height + 3 * narrow.width - 1) / (3 * narrow.width);
        assert_eq!(narrow.height - fill - narrow.y, 12);
        assert!(narrow.height > 18);
    }

    #[test]
    fn follows_clear_space_on_either_side_of_a_wide_split() {
        let mut c = Camera::default();
        let mut cells = [0; 252 * 70];
        let first = c.frame(252, 70, 0, &cells, false);
        let mut t = 0;
        for right in [true, false] {
            for row in cells.chunks_mut(252) {
                row[..126].fill(right as u8);
                row[126] = 1;
                row[127..].fill(!right as u8);
            }
            for _ in 0..160 {
                t += 100;
                let prev = c.view.x;
                let view = c.frame(252, 70, t, &cells, false);
                assert!(view.x.abs_diff(prev) <= 1);
                assert_eq!(
                    (view.y, view.width, view.height),
                    (first.y, first.width, first.height)
                );
            }
            let center = if right { 189 } else { 63 };
            assert!((c.view.anchor - c.view.x - center).abs() < 3);
        }
        let narrow = c.frame(128, 70, t + 1, &cells, false);
        assert!(narrow.anchor - narrow.x < 48);
    }

    #[test]
    fn moves_to_clear_space_then_holds_while_draining() {
        let mut c = Camera::default();
        let mut cells = [0; 100 * 30];
        let view = c.frame(100, 30, 0, &cells, false);
        assert_eq!(view.height * 2 / 3 - view.y, 20);
        for r in 13..23 {
            cells[100 * r..100 * r + 36].fill(1);
        }
        for t in 1..60 {
            c.frame(100, 30, t * 120, &cells, false);
        }
        assert!(c.view.anchor - c.view.x > 40);
        cells.fill(0);
        c.actor = Some((100, 29));
        for t in 60..110 {
            c.frame(100, 30, t * 120, &cells, false);
        }
        assert!(c.view.x > view.x && c.view.y > view.y);
        let last = c.view;
        bm_camera_pan(&mut c, -1, -1);
        let frozen = c.frame(100, 30, 14000, &cells, true);
        assert_eq!((last.x, last.y), (frozen.x, frozen.y));
        let moved = c.frame(100, 30, 15000, &cells, false);
        assert!(moved.x < last.x && moved.y < last.y);
        bm_camera_pan(&mut c, 0, 0);
        assert!(!c.manual);
    }
}
