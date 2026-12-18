//! Unit tests for 2D water physics, multi-basin drains, vortex funnels,
//! and parabolic waterfalls.
use super::outlet::Outlet;
use super::{Pool, FULL};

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
        assert!((pool.depth.iter().sum::<f32>() - 40.).abs() < 0.02);
        assert!(pool.depth[80..100]
            .iter()
            .enumerate()
            .all(|(x, &depth)| depth == 0. || x == 10 || x == 11));
    }
    assert!(pool.depth[140..].iter().sum::<f32>() > 39.);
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
        assert!((pool.depth.iter().sum::<f32>() - 40.).abs() < 0.02);
    }
    assert!(wave);
}

#[test]
fn text_stays_watertight_when_closed_and_seeps_gently_while_draining() {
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
    pool.draining = true;
    pool.step(20, 4, &solid);
    let first_step = pool.depth[40..].iter().sum::<f32>();
    assert!(first_step > 2. && first_step < 6., "drain-only seep: {first_step}");
    pool.step(20, 4, &solid);
    assert!((pool.depth[40..].iter().sum::<f32>() - first_step).abs() < 0.01);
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
        assert!((p.depth.iter().sum::<f32>() - initial).abs() < 0.05);
        for y in 4..10 {
            if p.depth[y * w + 22..y * w + 32].iter().any(|&d| d > 0.05) {
                arced_past_lip = true;
            }
        }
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
fn drain_relocates_away_from_button_obstruction_and_drains_split_basins() {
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
        p.step(w, h, &solid);
    }
    let left_after: f32 = (0..78).map(|x| p.column(&solid, x)).sum();
    let right_after: f32 = (80..w).map(|x| p.column(&solid, x)).sum();
    assert!(left_after < left_before - 80.);
    assert!(right_after < right_before - 80.);
    assert!(d.head > 0., "expected funnel in unobstructed right basin");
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
fn glyph_permeation_rates_order_by_porosity_and_conserve_dots() {
    use super::permeation::{
        classify_glyph, drop_permeation, GLYPH_CAVITY, GLYPH_CUP, GLYPH_DENSE, GLYPH_OPEN,
        GLYPH_SEALED, GLYPH_SLANT, GLYPH_SPARSE, GLYPH_TEXT,
    };
    // One solid inverted cell holds 2 half-columns * FULL (4.0) = 8.0 Braille dots and is watertight.
    assert_eq!(2.0 * super::FULL, 8.0);
    assert_eq!(classify_glyph(b' ' as u32, 0x08, 1), GLYPH_SEALED);
    assert_eq!(classify_glyph(0x2588, 0, 1), GLYPH_SEALED);
    assert_eq!(classify_glyph(b' ' as u32, 0, 1), GLYPH_OPEN);
    assert_eq!(classify_glyph(b'.' as u32, 0, 1), GLYPH_SPARSE);
    assert_eq!(classify_glyph(b'/' as u32, 0, 1), GLYPH_SLANT);
    assert_eq!(classify_glyph(b'A' as u32, 0, 1), GLYPH_TEXT);
    assert_eq!(classify_glyph(b'o' as u32, 0, 1), GLYPH_CAVITY);
    assert_eq!(classify_glyph(b'u' as u32, 0, 1), GLYPH_CUP);
    assert_eq!(classify_glyph(b'#' as u32, 0, 1), GLYPH_DENSE);

    assert!(drop_permeation(GLYPH_OPEN) > drop_permeation(GLYPH_SPARSE));
    assert!(drop_permeation(GLYPH_SPARSE) > drop_permeation(GLYPH_SLANT));
    assert!(drop_permeation(GLYPH_SLANT) > drop_permeation(GLYPH_TEXT));
    assert!(drop_permeation(GLYPH_TEXT) > drop_permeation(GLYPH_CAVITY));
    assert!(drop_permeation(GLYPH_CAVITY) > drop_permeation(GLYPH_CUP));
    assert!(drop_permeation(GLYPH_CUP) > drop_permeation(GLYPH_DENSE));
    assert!(drop_permeation(GLYPH_DENSE) > drop_permeation(GLYPH_SEALED));
    assert_eq!(drop_permeation(GLYPH_SEALED), 0.0);

    // Measure seepage from isolated 1-column basins floored by each glyph class.
    let measure_seeped = |glyph: u8| -> f32 {
        let (cols, h) = (5, 6);
        let w = cols * 2;
        let mut solid = vec![GLYPH_OPEN; cols * h];
        // Build watertight side walls at col 1 and col 3 around col 2.
        for r in 0..h {
            solid[r * cols + 1] = GLYPH_SEALED;
            solid[r * cols + 3] = GLYPH_SEALED;
        }
        solid[2 * cols + 2] = glyph;
        let mut p = Pool {
            flow_mode: super::FlowMode::Porous,
            ..Pool::default()
        };
        p.step(w, h, &solid);
        p.add(1, 4, 3.6);
        p.add(1, 5, 3.6);
        let initial = p.accounted_water();
        for _ in 0..16 {
            p.step(w, h, &solid);
        }
        assert!(
            (p.accounted_water() - initial).abs() < 1e-3,
            "mass drift for glyph {glyph}: {} vs {initial}",
            p.accounted_water()
        );
        // Sum water that reached rows below the glyph shelf (rows 3..h).
        (3..h)
            .flat_map(|r| [p.depth[r * w + 4], p.depth[r * w + 5]])
            .sum()
    };

    let s_sparse = measure_seeped(GLYPH_SPARSE);
    let s_slant = measure_seeped(GLYPH_SLANT);
    let s_text = measure_seeped(GLYPH_TEXT);
    let s_cavity = measure_seeped(GLYPH_CAVITY);
    let s_dense = measure_seeped(GLYPH_DENSE);
    let s_sealed = measure_seeped(GLYPH_SEALED);

    assert!(s_sparse > s_slant, "{s_sparse} vs {s_slant}");
    assert!(s_slant > s_text, "{s_slant} vs {s_text}");
    assert!(s_text > s_cavity, "{s_text} vs {s_cavity}");
    assert!(s_cavity > s_dense, "{s_cavity} vs {s_dense}");
    assert!(s_dense > 0.2, "expected nonzero dense seepage, got {s_dense}");
    assert_eq!(s_sealed, 0.0);
}

#[test]
fn cupped_glyph_retains_meniscus_and_cavity_glyph_nucleates_bubbles() {
    use super::permeation::{GLYPH_CAVITY, GLYPH_CUP, GLYPH_OPEN, GLYPH_SEALED};
    use super::waterfall::WFX_BUBBLE;

    // 1. Cupped glyph ('u') retains ~1.8 dots per half-column meniscus in Porous mode.
    let (cols, h) = (5, 6);
    let w = cols * 2;
    let mut solid = vec![GLYPH_OPEN; cols * h];
    for r in 0..h {
        solid[r * cols + 1] = GLYPH_SEALED;
        solid[r * cols + 3] = GLYPH_SEALED;
    }
    solid[2 * cols + 2] = GLYPH_CUP;
    let mut cup_pool = Pool {
        flow_mode: super::FlowMode::Porous,
        ..Pool::default()
    };
    cup_pool.step(w, h, &solid);
    cup_pool.add(1, 4, 1.5);
    cup_pool.add(1, 5, 1.5);
    for _ in 0..24 {
        cup_pool.step(w, h, &solid);
    }
    let retained = cup_pool.depth[w + 4] + cup_pool.depth[w + 5];
    assert!(retained > 2.9, "cupped glyph should hold meniscus, retained {retained}");

    // Adding excess water above meniscus overflows cleanly below while keeping meniscus.
    cup_pool.add(1, 4, 2.0);
    cup_pool.add(1, 5, 2.0);
    for _ in 0..24 {
        cup_pool.step(w, h, &solid);
    }
    let below: f32 = (3..h)
        .flat_map(|r| [cup_pool.depth[r * w + 4], cup_pool.depth[r * w + 5]])
        .sum();
    let kept = cup_pool.depth[w + 4] + cup_pool.depth[w + 5];
    assert!(below > 1.5, "excess over cupped glyph should drip below, got {below}");
    assert!(kept >= 3.4, "cupped meniscus should remain filled, got {kept}");

    // 2. Submerging an enclosed-loop glyph ('o' / '0' / '8' = GLYPH_CAVITY) nucleates rising cavitation bubbles!
    let mut cav_solid = vec![GLYPH_OPEN; 12 * 8];
    cav_solid[5 * 12 + 6] = GLYPH_CAVITY;
    let mut cav_pool = Pool::default();
    cav_pool.step(24, 8, &cav_solid);
    for x in 0..24 {
        if cav_solid[7 * 12 + x / 2] == GLYPH_OPEN {
            cav_pool.add(7, x, 16.0);
        }
    }
    let mut saw_bubble = false;
    for _ in 0..12 {
        cav_pool.step(24, 8, &cav_solid);
        if cav_pool.fx_kind.contains(&WFX_BUBBLE) || !cav_pool.bubbles.is_empty() {
            saw_bubble = true;
            break;
        }
    }
    assert!(saw_bubble, "submerged GLYPH_CAVITY should release cavitation bubbles");
}

#[test]
fn thermal_freeze_thaw_and_evaporation_conserve_accounted_water() {
    use super::waterfall::WFX_ICE;
    let empty = vec![0_u8; 16 * 8];
    let mut p = Pool::default();
    p.step(32, 8, &empty);
    for x in 0..32 {
        p.add(7, x, 3.0);
    }
    p.step(32, 8, &empty);
    let initial = p.accounted_water();

    // 1. Sub-freezing outside temperature (-8 C) forms surface rime ice (`WFX_ICE`).
    super::bm_pool_set_thermal(&mut p, -8.0, true, false);
    for _ in 0..30 {
        p.step(32, 8, &empty);
    }
    assert!(p.ice_cover > 0.25);
    assert!(p.fx_kind.contains(&WFX_ICE));
    assert!((p.accounted_water() - initial).abs() < 1e-3);

    // 2. Warming to +12 C thaws surface ice smoothly.
    super::bm_pool_set_thermal(&mut p, 12.0, true, false);
    for _ in 0..80 {
        p.step(32, 8, &empty);
    }
    assert_eq!(p.ice_cover, 0.0);
    assert!(!p.fx_kind.contains(&WFX_ICE));

    // 3. Hot dry air (+38 C, not raining) evaporates surface film into `evaporated_dots`
    //    while `accounted_water` stays strictly conserved!
    super::bm_pool_set_thermal(&mut p, 38.0, true, false);
    for _ in 0..50 {
        p.step(32, 8, &empty);
    }
    assert!(p.evaporated_dots > 0.5, "expected evaporation, got {}", p.evaporated_dots);
    assert!((p.accounted_water() - initial).abs() < 1e-3);
}
