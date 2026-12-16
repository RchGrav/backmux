//! Dividers sit above a single pool. Vertical dividers are permeable.
//! Horizontal ledges drain across the nearest junction, even after a drag.
use super::{Pool, FULL};

#[repr(C)]
#[derive(Clone, Copy)]
struct Divider {
    at: i32,
    from: i32,
    to: i32,
    vertical: i32,
}

fn drain(pool: &mut Pool, solid: &mut [u8], cols: usize, rows: usize, lines: &[Divider]) {
    for d in lines {
        if d.vertical != 0 {
            let x = d.at as usize;
            if x >= cols {
                continue;
            }
            for y in d.from.max(0) as usize..(d.to as usize).min(rows) {
                solid[y * cols + x] = 0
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
        solid[y * cols + l..y * cols + r].fill(2);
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
        // If the display changed size the next solver step first repositions the water.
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
                let mut room = (FULL - pool.depth[dst]).clamp(0., 1.);
                if room == 0. {
                    continue;
                }
                // Flow under the name bar and into the adjacent lower pane.
                solid[dst / 2] = 0;
                for dx in 1..=8 {
                    let src_x = (cut as i32 - dir * dx) as usize;
                    if !(l..r).contains(&src_x) {
                        continue;
                    }
                    let src = 2 * ((y - 1) * cols + src_x) + lane as usize % 2;
                    let flow = pool.depth[src].min(room);
                    pool.depth[src] -= flow;
                    pool.depth[dst] += flow;
                    room -= flow;
                    if room <= 0. {
                        break;
                    }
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
        pool.add(3, x, 4.)
    }
    for step in 0..160 {
        if step == 6 {
            lines[0].at = 5;
            lines[1].at = 3;
        }
        solid.fill(0);
        drain(&mut pool, &mut solid, 12, 10, &lines);
        if step == 0 {
            assert!(pool.depth[5 * 24 + 16] > 0.)
        }
        pool.step(24, 10, &solid);
    }
    assert!((pool.depth.iter().sum::<f32>() - 48.).abs() < 0.01);
    let bottom = &pool.depth[9 * 24..];
    assert!(bottom.iter().all(|v| *v > 1. && *v < 3.));
}
