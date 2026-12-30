//! Regressions for `#177` snowman feature stability under Blizzard saltation,
//! co-falling stack contact retention, short-contact-loss hysteresis vs immediate
//! genuine toppling reset, and read-only `can_grab_at(col, row)`.
use crate::snow_ref::math::{RefVec2, SplitMixSnowRng};
use crate::snow_ref::SnowRefEngine;
use crate::{EngineWorld, MATERIAL_SNOW};
use backmux_weather::{EnvironmentReport, SnowSeverity};
use fluitty_core::{ParticleSpawn, SubpixelSample};
use fluitty_scene_api::{PlayableBounds, WorldConfig};

fn count_snowman_accents(samples: &[SubpixelSample]) -> (usize, usize, usize, usize) {
    let mut eyes = 0usize;
    let mut nose = 0usize;
    let mut scarf = 0usize;
    let mut arms = 0usize;
    for s in samples {
        if s.alpha == 0 && s.rgb == [0, 0, 0] {
            eyes += 1;
        } else if s.alpha == 255 && s.rgb == [255, 132, 36] {
            nose += 1;
        } else if s.alpha == 255 && s.rgb[0] >= 198 && s.rgb[1] <= 74 && s.rgb[2] <= 52 {
            scarf += 1;
        } else if s.alpha == 255 && s.rgb == [186, 128, 72] {
            arms += 1;
        }
    }
    (eyes, nose, scarf, arms)
}

fn settled_blizzard_snowman_world() -> EngineWorld {
    let mut w = EngineWorld::new(WorldConfig {
        world_seed: 0x517c_c1b7_2722_0a95,
        ..WorldConfig::default()
    });
    w.set_viewport(100, 30);
    w.set_ground_bounds(PlayableBounds {
        row_start: 1,
        row_end: 29,
        col_start: 0,
        col_end: 100,
    });
    w.apply_environment_report(&EnvironmentReport {
        snow_severity: SnowSeverity::Blizzard,
        wind_x: 0.85,
        ambient_c: -4.0,
        ..EnvironmentReport::default()
    });
    w.spawn_snowman(0.7);
    w
}

#[test]
fn blizzard_410_tick_snowman_keeps_unbroken_head_features_and_monotonic_head_age() {
    // Exact strict_magma / solar_column #177 Blizzard repro:
    // 100x30, PlayableBounds(1, 29, 0, 100), spawn_snowman(0.7), 410 x 16ms ticks at
    // SnowSeverity::Blizzard, wind=0.85 (covers 4960/4976/4992/5120/5168ms).
    let mut w = settled_blizzard_snowman_world();
    let mut samples = Vec::new();
    let mut prev_head_s = 0.0f64;
    let mut saw_formed = false;

    for tick in 1..=410u32 {
        w.step_ns(16_000_000);
        let balls = &w.snow_ref().hand.balls;
        let head = balls
            .all
            .iter()
            .max_by(|a, b| a.z.total_cmp(&b.z))
            .expect("head ball present");
        if head.seconds_as_head > 0.15 {
            saw_formed = true;
        }
        if saw_formed {
            assert!(
                head.seconds_as_head + 1e-12 >= prev_head_s,
                "tick {tick} ({}ms): head seconds_as_head regressed from {prev_head_s} to {}",
                tick * 16,
                head.seconds_as_head
            );
            assert!(
                head.on.is_some() || head.unstacked_head_s > 0.0,
                "tick {tick} ({}ms): head dropped attachment without hysteresis",
                tick * 16
            );
            assert!(
                head.has_scarf,
                "tick {tick} ({}ms): scarf disappeared under Blizzard wind",
                tick * 16
            );
            samples.clear();
            w.collect_subpixel_samples(&mut samples);
            let (eyes, nose, scarf, arms) = count_snowman_accents(&samples);
            assert!(
                eyes > 0 && nose > 0 && scarf > 0 && arms > 0,
                "tick {tick} ({}ms): snowman features flickered out (eyes={eyes}, nose={nose}, scarf={scarf}, arms={arms})",
                tick * 16
            );
        }
        prev_head_s = head.seconds_as_head;
        if tick >= 200 {
            assert!(saw_formed, "snowman must be formed by tick 200");
        }
    }
    assert!(saw_formed);
    assert_eq!(w.snowman_count(), 1);
}

#[test]
fn forced_two_tick_vertical_micro_bounce_preserves_features_and_reattaches_on_tick_three() {
    let bounds = PlayableBounds {
        row_start: 1,
        row_end: 29,
        col_start: 0,
        col_end: 100,
    };
    let mut snow = SnowRefEngine::new(100, 30, bounds, 42);
    snow.spawn_snowman(0.5);
    for _ in 0..80 {
        snow.step_16ms(0.016);
    }

    let head_idx = snow
        .hand
        .balls
        .all
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.z.total_cmp(&b.z))
        .map(|(i, _)| i)
        .expect("head");
    let head_id = snow.hand.balls.all[head_idx].id;
    let mid_id = snow.hand.balls.all[head_idx]
        .on
        .expect("head stacked on middle");
    let pre_head_s = snow.hand.balls.all[head_idx].seconds_as_head;
    assert!(pre_head_s > 1.0 && snow.hand.balls.all[head_idx].has_scarf);

    // Force a 1.5 ref-unit vertical separation (> 0.75 co-fall tolerance so b.on clears for 2 ticks,
    // landing back on mid_id on tick 3 under g = -1500 ref/s^2).
    snow.hand.balls.all[head_idx].z += 1.5;
    snow.hand.balls.all[head_idx].vz = 0.0;

    let mut samples = Vec::new();
    for bounce_tick in 1..=2 {
        snow.step_16ms(0.016);
        let h = snow.hand.balls.get(head_id).expect("head alive");
        assert!(
            h.on.is_none(),
            "bounce tick {bounce_tick}: expected brief unstacked micro-bounce"
        );
        assert!(
            h.unstacked_head_s > 0.0 && h.unstacked_head_s <= 0.12,
            "bounce tick {bounce_tick}: expected bounded hysteresis, got {}",
            h.unstacked_head_s
        );
        assert!(
            (h.seconds_as_head - pre_head_s).abs() < 1e-9,
            "bounce tick {bounce_tick}: seconds_as_head must be preserved"
        );
        assert!(h.has_scarf, "bounce tick {bounce_tick}: scarf must persist");
        samples.clear();
        snow.collect_samples(&mut samples);
        let (eyes, nose, scarf, arms) = count_snowman_accents(&samples);
        assert!(
            eyes > 0 && nose > 0 && scarf > 0 && arms > 0,
            "bounce tick {bounce_tick}: features must stay rendered (eyes={eyes}, nose={nose}, scarf={scarf}, arms={arms})"
        );
    }

    // Tick 3: head reattaches to mid_id, clears hysteresis, and advances seconds_as_head monotonically.
    snow.step_16ms(0.016);
    let h = snow.hand.balls.get(head_id).expect("head alive");
    assert_eq!(h.on, Some(mid_id), "head must reattach on tick 3");
    assert_eq!(h.unstacked_head_s, 0.0);
    assert!(
        h.seconds_as_head > pre_head_s,
        "seconds_as_head must resume increasing monotonically after reattach"
    );
    assert!(h.has_scarf);
}

#[test]
fn genuine_toppling_immediately_resets_head_features_and_scarf() {
    let bounds = PlayableBounds {
        row_start: 1,
        row_end: 29,
        col_start: 0,
        col_end: 100,
    };
    let make_ready = || {
        let mut s = SnowRefEngine::new(100, 30, bounds, 99);
        s.spawn_snowman(0.5);
        for _ in 0..80 {
            s.step_16ms(0.016);
        }
        let head_idx = s
            .hand
            .balls
            .all
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.z.total_cmp(&b.z))
            .map(|(i, _)| i)
            .expect("head");
        let head_id = s.hand.balls.all[head_idx].id;
        let base_id = s.hand.balls.chain_ids(head_id)[0];
        assert!(s.hand.balls.all[head_idx].seconds_as_head > 1.0);
        assert!(s.hand.balls.all[head_idx].has_scarf);
        (s, head_id, base_id)
    };

    // 1. Lateral knock-off beyond 0.75 * (r_head + r_mid) immediately clears head features.
    {
        let (mut s, head_id, _) = make_ready();
        let hi = s.hand.balls.index_of(head_id).unwrap();
        let mid_id = s.hand.balls.all[hi].on.unwrap();
        let sum_r = s.hand.balls.all[hi].radius() + s.hand.balls.get(mid_id).unwrap().radius();
        s.hand.balls.all[hi].x += sum_r * 0.9;
        s.hand.balls.all[hi].on = None;
        s.step_16ms(0.016);
        let h = s.hand.balls.get(head_id).expect("head alive");
        assert_eq!(h.seconds_as_head, 0.0);
        assert!(!h.has_scarf);
        assert_eq!(h.unstacked_head_s, 0.0);
        let mut samples = Vec::new();
        s.collect_samples(&mut samples);
        let (eyes, nose, scarf, _) = count_snowman_accents(&samples);
        assert_eq!((eyes, nose, scarf), (0, 0, 0));
    }

    // 2. Ground impact immediately clears head features even near torso horizontally.
    {
        let (mut s, head_id, _) = make_ready();
        let hi = s.hand.balls.index_of(head_id).unwrap();
        let r = s.hand.balls.all[hi].radius();
        s.hand.balls.all[hi].x += r * 2.4;
        s.hand.balls.all[hi].z = r - 0.5;
        s.hand.balls.all[hi].on = None;
        s.step_16ms(0.016);
        let h = s.hand.balls.get(head_id).expect("head alive");
        assert!(h.grounded);
        assert_eq!(h.seconds_as_head, 0.0);
        assert!(!h.has_scarf);
        assert_eq!(h.unstacked_head_s, 0.0);
    }

    // 3. BaseTug collapse plops stack and clears snowman features immediately.
    {
        let (mut s, _, base_id) = make_ready();
        let bx = s.hand.balls.get(base_id).unwrap().x;
        let bz = s.hand.balls.get(base_id).unwrap().z;
        s.hand.pointer = RefVec2::new(bx, bz);
        s.hand.balls.hold(base_id);
        s.step_16ms(0.016);
        s.hand.pointer = RefVec2::new(bx + 25.0, bz);
        for _ in 0..10 {
            s.step_16ms(0.016);
            if !s.hand.balls.plops.is_empty() {
                break;
            }
        }
        assert!(
            !s.hand.balls.plops.is_empty(),
            "BaseTug must trigger snowman collapse plop"
        );
        assert_eq!(s.snowman_count(), 0);
        let mut samples = Vec::new();
        s.collect_samples(&mut samples);
        let (eyes, nose, scarf, _) = count_snowman_accents(&samples);
        assert_eq!((eyes, nose, scarf), (0, 0, 0));
    }

    // 4. Fourth ball landing on head (chain.len() > 3) plops stack and clears head features,
    // and stacking a new ball onto a 2-tier head (carries(head_id)) immediately clears old head.
    {
        let (mut s, head_id, _) = make_ready();
        let (hx, hz, hr) = {
            let h = s.hand.balls.get(head_id).unwrap();
            (h.x, h.z, h.radius())
        };
        let r4 = (90.0f64 / 1.6 / std::f64::consts::PI).sqrt();
        let mut rng = SplitMixSnowRng::new(7);
        s.hand.balls.make(
            hx,
            hz + (hr + r4) * 0.85,
            0.0,
            -20.0,
            90.0,
            0.0,
            &mut s.drift,
            &mut rng,
        );
        s.step_16ms(0.016);
        assert!(
            s.hand
                .balls
                .get(head_id)
                .is_none_or(|h| h.seconds_as_head == 0.0 && !h.has_scarf),
            "4th ball stacked on head must immediately clear head features or plop stack"
        );
        assert_eq!(s.snowman_count(), 0);
    }
    {
        let mut s = SnowRefEngine::new(100, 30, bounds, 77);
        let mut rng = SplitMixSnowRng::new(77);
        let x = 400.0;
        let base_r = (800.0f64 / 1.6 / std::f64::consts::PI).sqrt();
        let mid_r = (400.0f64 / 1.6 / std::f64::consts::PI).sqrt();
        s.hand
            .balls
            .make(x, base_r, 0.0, 0.0, 800.0, 0.0, &mut s.drift, &mut rng);
        let old_head = s.hand.balls.make(
            x,
            base_r * 2.0 + mid_r,
            0.0,
            0.0,
            400.0,
            0.0,
            &mut s.drift,
            &mut rng,
        );
        for _ in 0..80 {
            s.step_16ms(0.016);
        }
        assert!(s.hand.balls.get(old_head).unwrap().seconds_as_head > 0.5);
        let (hx, hz, hr) = {
            let h = s.hand.balls.get(old_head).unwrap();
            (h.x, h.z, h.radius())
        };
        let top_r = (200.0f64 / 1.6 / std::f64::consts::PI).sqrt();
        s.hand.balls.make(
            hx,
            hz + (hr + top_r) * 0.85,
            0.0,
            -20.0,
            200.0,
            0.0,
            &mut s.drift,
            &mut rng,
        );
        s.step_16ms(0.016);
        let oh = s.hand.balls.get(old_head).expect("middle ball alive");
        assert!(s.hand.balls.carries(old_head));
        assert_eq!(oh.seconds_as_head, 0.0);
        assert!(!oh.has_scarf);
        assert_eq!(oh.unstacked_head_s, 0.0);
    }

    // 5. Hysteresis strictly expires after 0.12s if head stays unattached.
    {
        let (mut s, head_id, _) = make_ready();
        let hi = s.hand.balls.index_of(head_id).unwrap();
        s.hand.balls.all[hi].z += 4.0;
        s.hand.balls.all[hi].vz = 100.0;
        s.hand.balls.all[hi].on = None;
        for _ in 0..8 {
            // Keep ball unattached just above torso so only the 0.12s ceiling trips.
            if let Some(i) = s.hand.balls.index_of(head_id) {
                s.hand.balls.all[i].vz = 25.0;
            }
            s.step_16ms(0.016);
        }
        let h = s.hand.balls.get(head_id).expect("head alive");
        assert_eq!(h.seconds_as_head, 0.0);
        assert!(!h.has_scarf);
        assert_eq!(h.unstacked_head_s, 0.0);
    }
}

#[test]
fn can_grab_at_is_read_only_on_sky_snow_and_balls() {
    // 1. Unified SnowRefEngine / EnvironmentSim path.
    let mut w = settled_blizzard_snowman_world();
    for _ in 0..30 {
        w.step_ns(16_000_000);
    }
    let ptr_before = w.snow_ref().hand.pointer;
    let last_before = w.snow_ref().hand.last_pointer;
    let hand_before = w.snow_ref().hand.hand;
    let wakes_before = w.snow_ref().wakes.len();
    let held_before = w.snow_ref().hand.balls.held;

    // Empty high sky must return false; NaN must return false.
    assert!(!w.can_grab_at(20.0, 2.0));
    assert!(!w.snow_ref().can_grab_at(20.0, 2.0));
    assert!(!w.can_grab_at(f32::NAN, 10.0));

    // Over the standing snowman base (col_frac=0.7 on 100 cols -> ~col 70, bottom playable row ~27).
    let base = w
        .snow_ref()
        .hand
        .balls
        .all
        .iter()
        .min_by(|a, b| a.z.total_cmp(&b.z))
        .expect("base ball");
    let ball_col = (base.x / 8.0 - 0.5) as f32;
    let ball_row = ((w.snow_ref().ref_h - base.z) / 16.0 - 0.5) as f32;
    assert!(w.can_grab_at(ball_col, ball_row));
    assert!(w.snow_ref().can_grab_at(ball_col, ball_row));

    // Over accumulated snowbank on the floor far from the snowman.
    w.snow_ref_mut().drift.heap(80.0, 120.0, 18.0, 1.0);
    assert!(w.can_grab_at(15.0, 28.0));

    // Verify strictly read-only: zero pointer/wake/held state mutation.
    assert_eq!(w.snow_ref().hand.pointer, ptr_before);
    assert_eq!(w.snow_ref().hand.last_pointer, last_before);
    assert_eq!(w.snow_ref().hand.hand, hand_before);
    assert_eq!(w.snow_ref().wakes.len(), wakes_before);
    assert_eq!(w.snow_ref().hand.balls.held, held_before);

    // 2. Non-env SnowBallSystem + ParticlePool fallback path.
    let mut legacy = EngineWorld::new(WorldConfig::default());
    legacy.set_viewport(80, 24);
    assert!(!legacy.can_grab_at(10.0, 2.0));
    legacy
        .pool_mut()
        .spawn_batch(&[ParticleSpawn {
            x: 10.0,
            y: 0.0,
            z: 0.0,
            vx: 0.0,
            vy: 0.0,
            vz: 0.0,
            mass: 1.0,
            material: MATERIAL_SNOW,
            rgb: [240, 244, 255],
            support_row: None,
        }])
        .unwrap();
    assert!(!legacy.can_grab_at(10.0, 2.0));
    assert!(legacy.can_grab_at(10.0, 23.0));
    legacy.spawn_snowman(0.5);
    assert!(legacy.can_grab_at(40.0, 22.0));
}
