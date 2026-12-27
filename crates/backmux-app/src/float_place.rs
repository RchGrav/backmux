//! Find a temporary position without changing the user's saved rectangle.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub(crate) x: i32,
    pub(crate) y: i32,
    w: i32,
    h: i32,
}

impl Area {
    pub(crate) fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    fn overlap(self, other: Self) -> i64 {
        let w = (self.x + self.w).min(other.x + other.w) - self.x.max(other.x);
        let h = (self.y + self.h).min(other.y + other.h) - self.y.max(other.y);
        i64::from(w.max(0)) * i64::from(h.max(0))
    }

    fn centered(self, win: Self, cols: i32, rows: i32) -> Self {
        Self {
            x: (self.x + (self.w - win.w) / 2).clamp(0, cols - win.w),
            y: (self.y + (self.h - win.h) / 2).clamp(0, rows - win.h),
            ..win
        }
    }
}

// All coordinates are terminal cells. A zero-sized alternative disables reflow.
#[no_mangle]
pub extern "C" fn bm_float_place(home: Area, alt: Area, pane: Area, cols: i32, rows: i32) -> Area {
    // Protect the divider and label cells immediately around the pane.
    let edge = Area::new(pane.x - 1, pane.y - 1, pane.w + 2, pane.h + 2);
    if home.overlap(edge) == 0 || home.w > cols || home.h > rows {
        return home;
    }
    if pane.w >= cols - 2 && pane.h >= rows - 2 {
        return Area {
            x: (cols - home.w - 2).max(0),
            y: (rows - home.h).min(1),
            ..home
        };
    }
    let right = edge.x + edge.w;
    let bottom = edge.y + edge.h;
    let spaces = [
        Area::new(right, 0, cols - right, rows),
        Area::new(0, 0, edge.x, rows),
        Area::new(0, 0, cols, edge.y),
        Area::new(0, bottom, cols, rows - bottom),
    ];
    let mut best = None;
    for (reflow, win) in [home, alt].into_iter().enumerate() {
        if win.w <= 0 || win.h <= 0 || win.w > cols || win.h > rows {
            continue;
        }
        for space in spaces {
            if space.w <= 0 || space.h <= 0 {
                continue;
            }
            let candidate = space.centered(win, cols, rows);
            let dx = i64::from(candidate.x - home.x);
            let dy = i64::from(candidate.y - home.y);
            // Prefer a clear fit, then the chosen shape and the nearest center.
            let score = (
                candidate.overlap(pane),
                candidate.overlap(edge),
                reflow,
                dx * dx + 4 * dy * dy,
            );
            if best.is_none_or(|(old, _)| score < old) {
                best = Some((score, candidate));
            }
        }
    }
    best.map_or(home, |(_, area)| area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protect_labels_before_allowing_overlap() {
        let home = Area::new(10, 1, 30, 10);
        let pane = Area::new(0, 11, 60, 20);
        assert_eq!(bm_float_place(home, home, pane, 60, 31).y, 0);
        let tight = Area::new(0, 8, 60, 23);
        assert_eq!(bm_float_place(home, home, tight, 60, 31).y, 0);
    }

    #[test]
    fn reflow_only_when_it_exposes_more_of_the_pane() {
        let wide = Area::new(28, 1, 90, 25);
        let tall = Area::new(0, 0, 44, 48);
        let right = Area::new(60, 0, 60, 60);
        assert_eq!(
            bm_float_place(wide, tall, right, 120, 60),
            Area::new(7, 6, 44, 48)
        );
        assert_eq!(
            bm_float_place(wide, tall, Area::new(0, 0, 25, 60), 120, 60),
            wide
        );
        assert_eq!(
            bm_float_place(wide, tall, Area::new(0, 30, 120, 30), 120, 60),
            wide
        );
    }
}
