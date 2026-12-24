//! Unit tests for 2D water physics, multi-basin drains, vortex funnels,
//! and parabolic waterfalls.
use super::outlet::Outlet;
use super::{Pool, FULL};

fn stored(pool: &Pool) -> f32 {
    pool.depth.iter().sum::<f32>() + pool.parcels.iter().map(|d| d.volume).sum::<f32>()
}

#[test]
fn an_isolated_splash_spreads_symmetrically_and_settles() {
    let mut pool = Pool::default();
    let solid = [0; 24];
    pool.step(48, 1, &solid);
    pool.depth.fill(1.);
    pool.add(0, 24, 0.7);
    pool.step(48, 1, &solid);
    assert!(pool.depth[23] > 1.);
    assert_eq!(pool.depth[23], pool.depth[25]);
    assert_eq!(pool.depth[22], 1.);
    assert_eq!(pool.depth[26], 1.);
    for _ in 0..1000 {
        pool.step(48, 1, &solid);
    }
    assert!(pool.depth.iter().all(|d| (d - 48.7 / 48.).abs() < 0.0005));
}

#[test]
fn water_falls_into_new_rows_and_a_rising_floor_lifts_it() {
    let mut pool = Pool::default();
    let solid = [0; 32 * 8];
    pool.step(16, 2, &solid);
    for x in 0..16 {
        pool.add(1, x, 2.);
    }
    pool.step(16, 32, &solid);
    assert_eq!(&pool.depth[32..48], &[2.; 16]);
    assert!(pool.depth[48..].iter().all(|&d| d == 0.));
    for _ in 0..29 {
        pool.step(16, 32, &solid);
    }
    assert_eq!(&pool.depth[31 * 16..], &[2.; 16]);
    pool.step(16, 2, &solid);
    assert_eq!(&pool.depth[16..], &[2.; 16]);
}

#[test]
fn water_passes_through_a_single_space() {
    let mut pool = Pool::default();
    let mut solid = [0; 80];
    solid[40..50].fill(1);
    pool.step(20, 8, &solid);
    for x in 0..20 {
        pool.add(3, x, 2.);
    }
    pool.step(20, 8, &solid);
    assert_eq!(pool.depth[80..].iter().sum::<f32>(), 0.);
    solid[45] = 0;
    for _ in 0..180 {
        pool.step(20, 8, &solid);
        assert!((stored(&pool) - 40.).abs() < 0.02);
        assert!(pool.depth[80..100]
            .iter()
            .enumerate()
            .all(|(x, &depth)| depth == 0. || x == 10 || x == 11));
    }
    let fallen = pool.depth[140..].iter().sum::<f32>();
    assert!((3.9..30.).contains(&fallen), "through gap {fallen}");
}

#[test]
fn a_moving_wall_launches_a_wave_across_still_water() {
    let mut pool = Pool::default();
    let solid = [0; 60];
    pool.step(40, 3, &solid);
    pool.depth[80..].fill(1.);
    pool.first = 2;
    pool.step(32, 3, &solid);
    assert_eq!(pool.depth[64], 1.);
    assert!(pool.depth[93..].iter().any(|&d| d > 1.));
    let mut wave = false;
    for _ in 0..100 {
        pool.step(32, 3, &solid);
        wave |= pool.depth[64] > 1.25;
        assert!((stored(&pool) - 40.).abs() < 0.02);
    }
    assert!(wave);
}

#[test]
fn fresh_text_ledge_holds_shallow_water_until_draining() {
    let mut pool = Pool::default();
    let mut solid = [0; 40];
    solid[10..20].fill(1);
    pool.step(20, 4, &solid);
    for x in 0..20 {
        pool.add(0, x, 2.);
    }
    for _ in 0..20 {
        pool.step(20, 4, &solid);
    }
    assert_eq!(pool.depth[40..].iter().sum::<f32>(), 0.);
    for _ in 0..32 {
        pool.draining = true;
        pool.step(20, 4, &solid);
        assert!((stored(&pool) - 40.).abs() < 0.001);
    }
    let remaining = pool.depth[..20].iter().sum::<f32>();
    assert!((2.0..38.).contains(&remaining));
    for _ in 0..60 {
        pool.step(20, 4, &solid);
    }
    assert!((pool.depth[..20].iter().sum::<f32>() - remaining).abs() < 0.01);
}

#[test]
fn ledge_drain_displacement_and_resize() {
    let mut p = Pool::default();
    let mut solid = [0; 80];
    solid[40..50].fill(1);
    p.step(20, 8, &solid);
    for x in 0..20 {
        p.add(3, x, 2.);
    }
    for _ in 0..40 {
        p.step(20, 8, &solid);
    }
    assert!((p.depth[60..80].iter().sum::<f32>() - 40.).abs() < 0.02);
    solid[35] = 1;
    p.step(20, 8, &solid);
    assert_eq!(p.depth[70], 0.);
    solid.fill(0);
    for _ in 0..25 {
        p.step(20, 8, &solid);
    }
    assert!(p.depth[140..].iter().sum::<f32>() > 39.);
    for w in [12, 32, 14, 20] {
        p.step(w, 8, &vec![0; w * 4]);
        assert!((p.depth.iter().sum::<f32>() - 40.).abs() < 0.02);
        assert!(p.depth.iter().all(|v| (0.0..=FULL).contains(v)));
    }
}

#[test]
fn parabolic_waterfall_arcs_outward_off_ledge_and_conserves_volume() {
    let (w, h) = (60, 14);
    let cols = w / 2;
    let mut solid = vec![0_u8; cols * h];
    solid[3 * cols..3 * cols + 10].fill(2);
    let mut p = Pool::default();
    p.step(w, h, &solid);
    for x in 0..20 {
        p.add(2, x, 3.8);
    }
    let initial = 20. * 3.8;
    let mut arced_past_lip = false;
    for _ in 0..90 {
        p.step(w, h, &solid);
        assert!((stored(&p) - initial).abs() < 0.05);
        arced_past_lip |= p.parcels.iter().any(|drop| drop.x > 22. && (16. ..40.).contains(&drop.y));
    }
    assert!(arced_past_lip, "waterfall should arc horizontally past the ledge lip");
}

#[test]
fn air_enters_below_a_developing_funnel_then_the_pool_settles() {
    check_drain(32, 72.);
    check_drain(78, 164.);
}

fn check_drain(h: usize, depth: f32) {
    let w = 192;
    let solid = vec![0; w * h / 2];
    let mut p = Pool::default();
    p.step(w, h, &solid);
    for x in 0..w {
        p.add(h - 1, x, depth);
    }
    p.step(w, h, &solid);
    let mut d = Outlet {
        left: 28,
        ..Default::default()
    };
    let volume = |p: &Pool| p.depth.iter().map(|&v| v as f64).sum::<f64>();
    let mut remaining = volume(&p);
    let mut vent = false;
    let mut hollow = 0;
    for tick in 1..=360 {
        d = p.discharge(&solid, d);
        remaining -= d.flow as f64;
        p.step(w, h, &solid);
        assert!(
            (volume(&p) - remaining).abs() < 0.15,
            "lost water on step {tick}: got {}, expected {remaining}",
            volume(&p)
        );
        let axis = p.vortex.axis();
        if axis > 0 {
            let floor = (h - 1) * w + axis;
            vent |= p.depth[floor] < FULL - 0.2 && p.depth[floor - w] > 1.;
            let height = |x| p.column(&solid, x);
            if axis + 14 < w
                && height(axis) < 0.1
                && height(axis + 4) > 8.
                && height(axis + 14) > height(axis + 4)
                && d.stream[0][7] == 0
                && d.stream[0][0] > 0
                && d.stream[0][13] > 0
            {
                hollow += 1;
            }
        }
    }
    assert!(vent);
    assert!(hollow > 45, "{hollow} steps with an open air core");
    assert!(
        d.flow > 4. && d.head < depth - 7.,
        "the pool must keep feeding the drain"
    );
    for _ in 0..240 {
        p.step(w, h, &solid);
    }
    assert_eq!(p.vortex.axis(), 0);
    assert!((volume(&p) - remaining).abs() < 0.15);
    for x in 0..w {
        assert!((p.column(&solid, x) - remaining as f32 / w as f32).abs() < 0.35);
    }
}

#[test]
fn the_hole_stays_under_the_button_and_split_basins_still_drain() {
    let (w, h) = (160, 24);
    let cols = w / 2;
    let mut solid = vec![0_u8; cols * h];
    for y in 0..h {
        solid[y * cols + 39] = 2;
    }
    solid[18 * cols + 12] = 1;
    solid[18 * cols + 13] = 1;

    let mut p = Pool::default();
    p.step(w, h, &solid);
    for x in 0..w {
        if solid[(h - 1) * cols + x / 2] == 0 {
            p.add(h - 1, x, 56.);
        }
    }
    p.step(w, h, &solid);
    let left_before: f32 = (0..78).map(|x| p.column(&solid, x)).sum();
    let right_before: f32 = (80..w).map(|x| p.column(&solid, x)).sum();

    let mut d = Outlet {
        left: 10,
        ..Default::default()
    };
    for _ in 0..90 {
        d = p.discharge(&solid, d);
        assert_eq!(p.active_drains[0].left_col, 10);
        assert_eq!(p.vortex.axis(), 0, "a whirlpool belongs under the button only");
        p.step(w, h, &solid);
    }
    let left_after: f32 = (0..78).map(|x| p.column(&solid, x)).sum();
    let right_after: f32 = (80..w).map(|x| p.column(&solid, x)).sum();
    assert!(left_after < left_before - 80.);
    assert!(right_after < right_before - 80.);
}

#[test]
fn the_whirlpool_goes_where_the_button_goes() {
    let (w, h) = (160, 24);
    let solid = vec![0; w * h / 2];
    let mut p = Pool::default();
    p.step(w, h, &solid);
    for x in 0..w {
        p.add(h - 1, x, 84.);
    }
    p.step(w, h, &solid);
    let mut d = Outlet::default();
    for left in [12, 55] {
        d.left = left;
        let mut open = 0;
        for _ in 0..90 {
            d = p.discharge(&solid, d);
            p.step(w, h, &solid);
            let axis = 2 * left as usize + 7;
            open += usize::from(p.vortex.axis() == axis && p.column(&solid, axis) < 0.1);
        }
        assert!(open > 10, "{open} steps with an open whirlpool over column {left}");
    }
}

#[test]
fn a_whirlpool_keeps_its_spin_while_its_button_is_dragged() {
    let (w, h) = (160, 24);
    let solid = vec![0; w * h / 2];
    let mut p = Pool::default();
    p.step(w, h, &solid);
    for x in 0..w {
        p.add(h - 1, x, 84.);
    }
    p.step(w, h, &solid);
    let mut d = Outlet { left: 12, ..Default::default() };
    let mut spin = 0.;
    let mut open = 0;
    for tick in 0..150 {
        d.left += i32::from(tick >= 60 && d.left < 42 && tick % 2 == 0);
        d = p.discharge(&solid, d);
        p.step(w, h, &solid);
        if tick == 59 {
            spin = p.vortex.circulation;
        }
        assert!(tick < 60 || p.vortex.circulation > 0.9 * spin, "lost its spin at step {tick}");
        open += usize::from(tick > 120 && p.column(&solid, 2 * 42 + 7) < 0.1);
    }
    assert!(spin > 2. && p.vortex.axis() == 2 * 42 + 7);
    assert!(open > 5, "open to the floor again on {open} steps");
}

#[test]
fn a_shallow_pool_drains_without_spinning_or_touching_a_higher_pool() {
    let (w, h) = (96, 16);
    let mut p = Pool::default();
    let mut solid = vec![0; w * h / 2];
    solid[w * 3..w * 3 + w / 2].fill(2);
    p.step(w, h, &solid);
    for x in 0..w {
        p.add(5, x, 3.);
        p.add(h - 1, x, 3.);
    }
    p.step(w, h, &solid);
    let mut d = Outlet {
        left: 12,
        ..Default::default()
    };
    let mut drained = 0.;
    for _ in 0..1600 {
        d = p.discharge(&solid, d);
        assert_eq!(d.head, 0.);
        assert_eq!(p.vortex.axis(), 0);
        drained += d.flow;
        p.step(w, h, &solid);
    }
    assert!((drained - w as f32 * 3.).abs() < 0.25, "drained {drained}");
    assert!(p.depth[w * 5..w * 6].iter().all(|v| (*v - 3.).abs() < 0.02));
}

#[test]
fn pressure_and_conservation() {
    let mut p = Pool::default();
    let mask = [0; 64 * 24];
    p.step(128, 24, &mask);
    for x in 0..128 {
        p.add(23, x, 64.);
    }
    p.step(128, 24, &mask);
    assert_eq!(p.head_and_reach(&mask, 23, 37, false), Some((64., 21)));
    let mut d = Outlet {
        left: 15,
        opening: 1.,
        ..Default::default()
    };
    let mut total = 0.;
    let volume = |p: &Pool| p.depth.iter().sum::<f32>();
    let initial = volume(&p);
    d = p.discharge(&mask, d);
    let first = d.flow;
    assert!(first > 0.);
    for tick in 0..100 {
        total += d.flow;
        p.step(128, 24, &mask);
        assert!((initial - total - volume(&p)).abs() < 0.15);
        d = p.discharge(&mask, d);
        assert!(d.flow > 0., "stopped at {tick}");
    }
    assert!(d.flow < first);
}

#[test]
fn standing_water_seeps_through_stacked_glyphs_but_respects_pane_walls() {
    for material in [1, 3, 4] {
        let mut pool = Pool::default();
        let mut solid = [0; 60];
        solid[10..20].fill(material);
        solid[20..30].fill(4);
        solid[40..50].fill(2);
        pool.step(20, 6, &solid);
        for x in 0..20 {
            pool.add(0, x, 2.);
        }
        for tick in 1..=4000 {
            pool.step(20, 6, &solid);
            let held = pool.depth[..20].iter().sum::<f32>();
            let fallen = pool.depth[60..80].iter().sum::<f32>();
            assert!((held + fallen - 40.).abs() < 0.02, "{tick}: {held} + {fallen}");
            if tick < 3750 {
                assert_eq!(fallen, 0.);
            }
            if tick == 4000 {
                assert!(fallen > 0. && held > 0.);
            }
        }
        assert!(pool.depth[100..].iter().all(|&d| d == 0.));
    }
}

#[test]
fn pressure_cannot_open_a_fresh_bar_and_drying_resets_the_wait() {
    let mut p = Pool::default();
    let mut solid = [0; 60];
    solid[40..50].fill(4);
    p.step(20, 6, &solid);
    p.depth[..80].fill(FULL);
    p.first = 0;
    p.step(20, 6, &solid);
    assert_eq!(p.depth[100..].iter().sum::<f32>(), 0.);
    for _ in 0..3748 {
        p.step(20, 6, &solid);
    }
    assert_eq!(p.depth[100..].iter().sum::<f32>(), 0.);
    p.depth.fill(0.);
    p.step(20, 6, &solid);
    for x in 0..20 {
        p.add(3, x, 1.);
    }
    for _ in 0..3749 {
        p.step(20, 6, &solid);
    }
    assert_eq!(p.depth[100..].iter().sum::<f32>(), 0.);
    for _ in 0..500 {
        p.step(20, 6, &solid);
    }
    assert!(p.depth[100..].iter().sum::<f32>() > 0.);
}

#[test]
fn through_text_reaches_the_lower_pool_through_two_separate_bars() {
    let (w, h) = (96, 32);
    let mut solid = vec![0; w * h / 2];
    for y in [12, 14] {
        solid[y * w / 2..(y + 1) * w / 2].fill(4);
    }
    let mut pool = Pool::default();
    pool.step(w, h, &solid);
    pool.flow_mode = super::FlowMode::Porous;
    pool.depth[7 * w..12 * w].fill(FULL);
    pool.depth[30 * w..].fill(FULL);
    pool.first = 7;
    let initial = pool.depth.iter().sum::<f32>();
    for _ in 0..1200 {
        pool.step(w, h, &solid);
    }
    let lower = pool.depth[24 * w..].iter().sum::<f32>();
    let total = pool.depth.iter().sum::<f32>();
    assert!((total - initial).abs() < 0.2, "volume {total} of {initial}");
    assert!(lower > 0.99 * initial, "lower pool {lower} of {initial}");
}

#[test]
fn letters_hold_a_bead_then_spill_onto_the_next_line() {
    let (w, h) = (32, 9);
    let mut p = Pool::default();
    let mut mask = [0; 16 * 9];
    mask[2 * 16 + 7] = 1;
    mask[6 * 16..7 * 16].fill(1);
    p.step(w, h, &mask);
    p.impact(1, 14, 1., 2.6);
    for _ in 0..40 {
        p.step(w, h, &mask);
        assert!((p.depth[w+14] + p.depth[w+15] - 1.).abs() < 0.001);
    }
    p.impact(1, 15, 3., 2.6);
    let mut spilled = false;
    for _ in 0..40 {
        p.step(w, h, &mask);
        spilled |= p.depth[5*w..6*w].iter().sum::<f32>() > 0.1;
    }
    assert!(spilled);
    assert!(p.depth[5 * w..6 * w].iter().sum::<f32>() > 0.1);
    assert_eq!(p.depth[7 * w..].iter().sum::<f32>(), 0.);
    for _ in 0..900 {
        p.step(w, h, &mask);
        assert!((stored(&p) - 4.).abs() < 0.001);
    }
    assert_eq!(p.spilled, 0.);
    assert_eq!(p.depth[8 * w..].iter().sum::<f32>(), 0.);
    assert!(p.depth[w+14] + p.depth[w+15] > 1.);
}

#[test]
fn runoff_splits_in_flight_and_lands_once_after_resize() {
    let mut pool = Pool::default();
    let mut mask = [0; 32 * 16];
    mask[3 * 32..3 * 32 + 8].fill(1);
    pool.step(64, 16, &mask);
    pool.add(2, 16, 2.4);
    pool.detach_ledge_waterfalls(2, &mask);
    assert_eq!(pool.parcels.len(), 2);
    assert!(pool.parcels[0].vx < pool.parcels[1].vx);
    mask.fill(0);
    for step in 0..40 {
        pool.step(if step < 4 { 64 } else { 54 }, 16, &mask);
        pool.frame(&mask);
        if step < 8 {
            assert!(pool.cover.iter().all(|&v| v == 0));
            assert!(pool.fx_dots.iter().any(|&v| v != 0));
            assert!(pool.has_water());
        }
        assert!((stored(&pool) - 2.4).abs() < 0.001);
    }
    assert!(pool.parcels.is_empty());
    assert!(pool.depth[15 * 54..].iter().sum::<f32>() > 2.399);
    assert_eq!(pool.spilled, 0.);
}

#[test]
fn one_drop_splashes_on_a_letter_without_painting_a_column() {
    let mut p = Pool::default();
    let mut mask = [0; 20 * 18];
    mask[5 * 20 + 10] = 1;
    p.step(40, 18, &mask);
    p.rain_impact(4, 20, 1., 2.6);
    assert_eq!(p.parcels.len(), 2);
    assert!(p.depth[4 * 40 + 20] > 0.8);
    let mut rose = false;
    let mut fell = false;
    for _ in 0..600 {
        p.step(40, 18, &mask);
        p.frame(&mask);
        rose |= p.parcels.iter().any(|d| d.y < 17.);
        fell |= p.parcels.iter().any(|d| d.y > 26.);
        assert!((stored(&p) - 1.).abs() < 0.001);
        assert!(p.fx_dots.iter().all(|v| v.count_ones() <= 2));
    }
    assert!(rose && fell);
    assert!(p.depth[4 * 40 + 20] + p.depth[4 * 40 + 21] > 0.8);
    assert!(p.depth[17 * 40..].iter().sum::<f32>() > 0.);
}

#[test]
fn unsupported_bead_falls_in_dots_without_a_column_of_water() {
    let mut pool = Pool::default();
    let mask = [0; 10 * 15];
    pool.step(20, 15, &mask);
    pool.add(2, 8, 0.8);
    let mut last = 11.2;
    let mut positions = 0;
    for _ in 0..80 {
        pool.step(20, 15, &mask);
        pool.frame(&mask);
        assert!((stored(&pool) - 0.8).abs() < 0.001);
        if let Some(drop) = pool.parcels.first() {
            assert!(drop.y > last && drop.y - last < 2.);
            assert!(pool.cover.iter().all(|&c| c == 0));
            last = drop.y;
            positions += 1;
        }
    }
    assert!(positions > 24);
    assert!(pool.depth[14 * 20..].iter().sum::<f32>() > 0.79);
}

#[test]
fn fast_rain_lifts_surface_water_without_multiplying_drops() {
    for depth in [0., 1., 2., 4.] {
        let mut p = Pool::default();
        p.step(20, 8, &[0; 80]);
        p.add(4, 10, depth);
        p.rain_impact(4, 10, 1., 2.5);
        assert_eq!(p.parcels.len(), 2);
        let spray = p.parcels.iter().map(|d| d.volume).sum::<f32>();
        assert!((spray - (0.16 + 0.25 * depth.min(2.))).abs() < 0.001);
        assert!((stored(&p) - (depth + 1.)).abs() < 0.001);
    }
}

#[test]
fn a_dry_cavity_cannot_draw_water_through_a_solid_ledge() {
    let mut pool = Pool::default();
    let mut solid = [0; 16 * 8];
    solid[2 * 16..3 * 16].fill(4);
    solid[6 * 16 + 7] = 1;
    pool.step(32, 8, &solid);
    for x in 0..32 {
        pool.add(1, x, FULL);
    }
    for _ in 0..200 {
        pool.step(32, 8, &solid);
        assert_eq!(pool.depth[3 * 32..].iter().sum::<f32>(), 0.);
        assert_eq!(stored(&pool), 32. * FULL);
    }
}
