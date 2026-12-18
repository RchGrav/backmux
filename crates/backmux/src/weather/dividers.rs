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

pub(super) fn drain(pool: &mut Pool, solid: &mut [u8], cols: usize, rows: usize, lines: &[Divider]) {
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
                if solid[dst / 2] != 0 { continue; }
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

#[no_mangle]
unsafe extern "C" fn bm_pool_dividers(
    pool: &mut Pool,
    solid: *mut u8,
    cols: i32,
    rows: i32,
    lines: *const Divider,
    n: usize,
) {
    let (w, h) = (cols as usize, rows as usize);
    drain(
        pool,
        std::slice::from_raw_parts_mut(solid, w * h),
        w,
        h,
        std::slice::from_raw_parts(lines, n),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
            assert!(pool.depth[y * 24 + 14..y * 24 + 24].iter().all(|&d| d == 0.));
        }
        assert!(pool.depth[5 * 24..].iter().all(|&d| d == 0.));
        assert!((pool.depth.iter().sum::<f32>() - 42.).abs() < 0.02);
    }
}
