//! Pane dividers over a water pool. In `Zone` and `Porous` flow modes,
//! vertical dividers are permeable and horizontal dividers cascade across
//! junctions into lower panes. In `Pane` containment mode, all dividers seal
//! each pane into an independent watertight container.
use super::waterfall::WFX_STREAM;
use super::{FlowMode, Pool, FULL};

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Divider {
    pub at: i32,
    pub from: i32,
    pub to: i32,
    pub vertical: i32,
}

pub(super) fn drain(
    pool: &mut Pool,
    solid: &mut [u8],
    cols: usize,
    rows: usize,
    lines: &[Divider],
) {
    let contain = pool.flow_mode == FlowMode::Pane;
    for d in lines {
        if d.vertical != 0 {
            let x = d.at as usize;
            if x >= cols {
                continue;
            }
            let fill_val = if contain { 2 } else { 0 };
            for y in d.from.max(0) as usize..(d.to as usize).min(rows) {
                solid[y * cols + x] = fill_val;
            }
        }
    }
    for d in lines.iter().filter(|d| d.vertical == 0) {
        let y = d.at as usize;
        let l = d.from.max(0) as usize;
        let r = (d.to as usize).min(cols);
        if y == 0 || y + 1 >= rows || l >= r {
            continue;
        }
        solid[y * cols + l..y * cols + r].fill(if contain { 2 } else { 0 });
        if contain {
            continue;
        }
        let cut = lines
            .iter()
            .filter(|v| {
                v.vertical != 0
                    && v.from <= d.at + 1
                    && v.to >= d.at - 1
                    && v.at >= d.from - 1
                    && v.at <= d.to
            })
            .min_by_key(|v| (v.at - (d.from + d.to) / 2).abs())
            .map_or((l + r) / 2, |v| v.at.max(0) as usize);

        if pool.w != cols * 2 || pool.h != rows {
            continue;
        }
        for dir in [-1_i32, 1] {
            for lane in 0..4 {
                let outlet = cut as i32 + dir * (2 + lane / 2);
                if !(0..cols as i32).contains(&outlet) {
                    continue;
                }
                let x = outlet as usize;
                let dst = 2 * ((y + 1) * cols + x) + lane as usize % 2;
                let mut room = (FULL - pool.depth[dst]).clamp(0., 1.15);
                if room == 0. {
                    continue;
                }
                if solid[dst / 2] != 0 {
                    continue;
                }
                // Draw from the lip adjacent to `cut` while pulling water along
                // the upper ledge toward the weir.
                let mut spilled = 0_f32;
                for dx in 1..=6 {
                    let src_x_i = cut as i32 - dir * dx;
                    if src_x_i < 0 {
                        continue;
                    }
                    let src_x = src_x_i as usize;
                    if !(l..r).contains(&src_x) {
                        continue;
                    }
                    let src = 2 * ((y - 1) * cols + src_x) + lane as usize % 2;
                    let flow = pool.depth[src].min(room);
                    if flow > 0. {
                        pool.depth[src] -= flow;
                        pool.depth[dst] += flow;
                        pool.first = pool.first.min(y + 1);
                        room -= flow;
                        spilled += flow;
                    }
                    if room <= 0. {
                        break;
                    }
                }
                if spilled > 0.05 {
                    let out_dot_x = (2 * x + lane as usize % 2) as f32 + 0.5;
                    let src_dot_x = (2 * cut) as f32 + 0.5;
                    pool.plot_wfx_line(
                        src_dot_x,
                        (y * 4) as f32,
                        out_dot_x,
                        ((y + 1) * 4 + 2) as f32,
                        WFX_STREAM,
                        200,
                    );
                }
            }
        }
    }
}

// Compare divider positions in terminal coordinates. An Ocean camera pan
// moves the whole scene under the divider without pushing water.
fn wake(pool: &mut Pool, lines: &[Divider], view_x: i32, view_y: i32) {
    if lines.len() != pool.splits.len() {
        pool.splits.clear();
    }
    for (i, line) in lines.iter().enumerate() {
        let (axis, along) = if line.vertical != 0 {
            (view_x, view_y)
        } else {
            (view_y, view_x)
        };
        let current = Divider {
            at: line.at - axis,
            from: line.from - along,
            to: line.to - along,
            vertical: line.vertical,
        };
        if i == pool.splits.len() {
            pool.splits.push(current);
            continue;
        }
        let old = std::mem::replace(&mut pool.splits[i], current);
        let delta = current.at - old.at;
        if delta == 0
            || current.vertical != old.vertical
            || current.from != old.from
            || current.to != old.to
            || pool.first >= pool.h
            || pool.flow_mode == FlowMode::Pane
        {
            continue;
        }
        // The moving edge imparts horizontal momentum. The basin solver
        // transfers water between adjacent columns and propagates the wake.
        let (col, top, bottom) = if line.vertical != 0 {
            (line.at, line.from, line.to)
        } else {
            (
                (line.from + line.to) / 2,
                line.at.min(old.at + axis),
                line.at.max(old.at + axis) + 1,
            )
        };
        let x = 2 * col;
        if x < 0 || x >= pool.w as i32 {
            continue;
        }
        let start = pool.first.max(top.max(0) as usize);
        if !(start..pool.h.min(bottom.max(0) as usize))
            .any(|y| pool.depth[y * pool.w + x as usize] > 0.1)
        {
            continue;
        }
        let push = (delta as f32).clamp(-6., 6.) * 0.85;
        for j in -5_i32..=5 {
            let strength = push * (6 - j.abs()) as f32 / 6.;
            let direction = if line.vertical != 0 {
                1.
            } else {
                j.signum() as f32
            };
            if x + j >= 0 {
                pool.add_impulse((x + j) as usize, strength * direction);
            }
        }
    }
}

#[no_mangle]
unsafe extern "C" fn bm_pool_dividers(
    pool: &mut Pool,
    solid: *mut u8,
    cols: i32,
    rows: i32,
    lines: *const Divider,
    n: usize,
    view_x: i32,
    view_y: i32,
) {
    if n == 0 {
        pool.splits.clear();
        return;
    }
    let (w, h) = (cols as usize, rows as usize);
    let lines = std::slice::from_raw_parts(lines, n);
    if pool.w == 2 * w && pool.h == h {
        wake(pool, lines, view_x, view_y);
    }
    // Ocean has no ledges. A stationary horizontal divider must not
    // transfer water as the camera moves past the surface.
    if pool.ocean.is_some() {
        return;
    }
    drain(
        pool,
        std::slice::from_raw_parts_mut(solid, w * h),
        w,
        h,
        lines,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divider_wake_travels_both_ways_only_when_the_split_moves() {
        let mut p = Pool::default();
        let solid = vec![0; 40 * 16];
        p.resize(80, 16);
        p.fill_sea(&solid);
        let initial = p.volume();
        let mut line = Divider {
            at: 14,
            from: 0,
            to: 16,
            vertical: 1,
        };
        wake(&mut p, &[line], 0, 0);
        line.at += 2;
        wake(&mut p, &[line], 2, 0);
        assert!(p.impulse.iter().all(|v| *v == 0.), "camera pan");
        line.at = 20;
        wake(&mut p, &[line], 2, 0);
        assert!(p.impulse[40] > 0.);
        let mut left = 0_f32;
        let mut right = 0_f32;
        for _ in 0..32 {
            p.level(&solid);
            let excursion = |x: usize| {
                (p.depth.iter().skip(x).step_by(80).sum::<f32>() - initial as f32 / 80.).abs()
            };
            left = left.max(excursion(29));
            right = right.max(excursion(51));
        }
        assert!(left > 0.12 && right > 0.12, "{left}, {right}");
        assert!((p.volume() - initial).abs() < 0.01);
        wake(&mut p, &[line], 2, 0);
        assert!(p.impulse.iter().all(|v| *v == 0.), "stationary split");
        wake(&mut p, &[], 0, 0);
        assert!(p.splits.is_empty());
    }

    #[test]
    fn horizontal_split_only_displaces_water_when_submerged() {
        let mut p = Pool::default();
        p.resize(80, 16);
        p.fill_sea(&[0; 40 * 16]);
        let mut line = Divider {
            at: 3,
            from: 0,
            to: 40,
            vertical: 0,
        };
        wake(&mut p, &[line], 0, 0);
        line.at = 6;
        wake(&mut p, &[line], 0, 0);
        assert!(p.impulse.iter().all(|v| *v == 0.));
        line.at = 12;
        wake(&mut p, &[line], 0, 0);
        assert!(p.impulse[37] < 0. && p.impulse[43] > 0.);
    }

    #[test]
    fn diagonal_spill_and_moving_split_conserve_volume() {
        let mut pool = Pool::default();
        let mut lines = [
            Divider {
                at: 6,
                from: 0,
                to: 12,
                vertical: 1,
            },
            Divider {
                at: 4,
                from: 0,
                to: 12,
                vertical: 0,
            },
        ];
        let mut solid = vec![0; 12 * 10];
        pool.step(24, 10, &solid);
        for x in 0..12 {
            pool.add(3, x, 4.);
        }
        for step in 0..160 {
            if step == 6 {
                lines[0].at = 5;
                lines[1].at = 3;
            }
            solid.fill(0);
            drain(&mut pool, &mut solid, 12, 10, &lines);
            if step == 0 {
                assert!(pool.depth[5 * 24 + 16] > 0.);
            }
            pool.step(24, 10, &solid);
        }
        assert!((pool.depth.iter().sum::<f32>() - 48.).abs() < 0.02);
        let bottom = &pool.depth[9 * 24..];
        assert!(bottom.iter().all(|v| *v > 1. && *v < 3.));
    }

    #[test]
    fn pane_containment_mode_seals_both_vertical_and_horizontal_splits() {
        let mut pool = Pool {
            flow_mode: FlowMode::Pane,
            ..Pool::default()
        };
        let lines = [
            Divider {
                at: 6,
                from: 0,
                to: 10,
                vertical: 1,
            },
            Divider {
                at: 4,
                from: 0,
                to: 12,
                vertical: 0,
            },
        ];
        let mut solid = vec![0; 12 * 10];
        drain(&mut pool, &mut solid, 12, 10, &lines);
        pool.step(24, 10, &solid);
        // Add water strictly into top-left pane (`cols 0..6`, `rows 0..4`).
        for x in 0..12 {
            pool.add(3, x, 3.5);
        }
        for _ in 0..120 {
            solid.fill(0);
            drain(&mut pool, &mut solid, 12, 10, &lines);
            pool.step(24, 10, &solid);
        }
        // Zero water leaked into right pane (`half_x >= 14`) or lower panes (`row >= 5`).
        for y in 0..4 {
            assert!(pool.depth[y * 24 + 14..y * 24 + 24]
                .iter()
                .all(|&d| d == 0.));
        }
        assert!(pool.depth[5 * 24..].iter().all(|&d| d == 0.));
        assert!((pool.depth.iter().sum::<f32>() - 42.).abs() < 0.02);
    }
}
