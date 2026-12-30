//! Exact `1e-5` `f64` numerical parity tests matching §13.1–13.3, Appendix B, and §3.2
//! of `Backmux-Snow-Physics-and-Interactions.md` (`BM-123`).
use crate::snow_ref::bank_slump::ball_radius_from_mass;
use crate::snow_ref::hand::HandController;
use crate::snow_ref::math::{FixedSnowRng, RefVec2};
use crate::snow_ref::piles::SnowPiles;
use crate::snow_ref::terrain::LooseDrift;
use crate::SnowRefEngine;
use backmux_weather::SnowSeverity;
use fluitty_scene_api::PlayableBounds;

struct RefSetup {
    piles: SnowPiles,
    drift: LooseDrift,
    hand: HandController,
    rng: FixedSnowRng,
}

impl RefSetup {
    fn new(t: f64) -> Self {
        let mut piles = SnowPiles::new();
        piles.fit_box(640);
        piles.fit_ground(640, 400.0);
        let mut drift = LooseDrift::new(645.0, 0.0, 0.0);
        let hand = HandController::new(drift.width);
        if t > 0.0 {
            drift.build_up(t);
            piles.grow(t, t);
        }
        Self {
            piles,
            drift,
            hand,
            rng: FixedSnowRng(0.5),
        }
    }

    fn step(&mut self, dt: f64) {
        self.hand.step(
            dt,
            400.0,
            &mut self.drift,
            &mut self.piles.on_box,
            &mut self.rng,
        );
    }
}

fn assert_close(actual: f64, expected: f64, label: &str) {
    assert!(
        (actual - expected).abs() < 1e-5,
        "{label}: actual={actual:.9} expected={expected:.9} diff={:.9}",
        (actual - expected).abs()
    );
}

#[test]
fn s13_1_surface_growth_probes() {
    for (t, a, b, c) in [
        (38.0, 4.206814, 8.794378, 0.0),
        (360.0, 6.654570, 42.123865, 0.0),
        (600.0, 6.655081, 52.941056, 0.0),
        (1680.0, 6.655082, 63.907565, 18.649806),
    ] {
        let s = RefSetup::new(t);
        assert_close(s.drift.depth[320], a, &format!("t={t} drift[320]"));
        assert_close(s.piles.on_box.depth[320], b, &format!("t={t} on_box[320]"));
        assert_close(s.piles.ground.depth[320], c, &format!("t={t} ground[320]"));
    }
}

#[test]
fn s13_2_sweep_plow_and_curl_probes() {
    for dx in [4.0, 14.0] {
        let mut s = RefSetup::new(38.0);
        s.hand.point(RefVec2::new(120.0, 5.0), true, &mut s.drift);
        for j in 1..=26 {
            s.hand.point(
                RefVec2::new(120.0 + (j as f64) * dx, 5.0),
                false,
                &mut s.drift,
            );
            s.step(0.016);
            if dx == 4.0 && j == 11 {
                assert_eq!(s.hand.balls.all.len(), 0);
                assert_close(s.hand.bank.mass, 116.818908, "dx=4 j=11 bank.mass");
                assert_close(s.hand.speed, 246.406331, "dx=4 j=11 speed");
            }
            if dx == 4.0 && j == 12 {
                assert_eq!(s.hand.balls.all.len(), 1);
                assert_close(s.hand.balls.all[0].mass, 175.016674, "dx=4 j=12 mass");
                assert_close(s.hand.balls.all[0].x, 179.946958, "dx=4 j=12 x");
                assert_close(s.hand.speed, 247.556305, "dx=4 j=12 speed");
            }
            if dx == 4.0 && j == 26 {
                assert_close(s.hand.balls.all[0].mass, 341.487189, "dx=4 j=26 mass");
                assert_close(s.hand.balls.all[0].x, 224.404333, "dx=4 j=26 x");
                assert_close(s.hand.speed, 249.988955, "dx=4 j=26 speed");
            }
            if dx == 14.0 {
                assert_eq!(s.hand.balls.all.len(), 0, "dx=14 j={j} must not form ball");
                if j == 12 {
                    assert_close(s.hand.speed, 866.447068, "dx=14 j=12 speed");
                    assert_close(s.hand.bank.mass, 223.945412, "dx=14 j=12 bank.mass");
                }
                if j == 26 {
                    assert_close(s.hand.speed, 874.961342, "dx=14 j=26 speed");
                    assert_close(s.hand.bank.mass, 211.848294, "dx=14 j=26 bank.mass");
                }
            }
        }
    }
}

#[test]
fn s13_3_spring_throw_and_floor_impact_thresholds() {
    let mut s = RefSetup::new(0.0);
    s.hand.point(RefVec2::new(200.0, 120.0), true, &mut s.drift);
    let bid = s
        .hand
        .balls
        .make(200.0, 120.0, 0.0, 0.0, 500.0, 0.0, &mut s.drift, &mut s.rng);
    s.hand.grab(&mut s.drift, &mut s.rng);
    for j in 1..=6 {
        let jf = j as f64;
        s.hand.point(
            RefVec2::new(200.0 + 12.0 * jf, 120.0 + 6.0 * jf),
            false,
            &mut s.drift,
        );
        s.step(0.016);
    }
    let before = {
        let b = s.hand.balls.get(bid).expect("held ball");
        (b.x, b.z, b.vx, b.vz)
    };
    s.hand.drop(&mut s.drift, &mut s.rng);
    let after = {
        let b = s.hand.balls.get(bid).expect("dropped ball");
        (b.x, b.z, b.vx, b.vz)
    };
    assert_eq!(before, after, "drop() must not mutate position or velocity");
    assert_close(after.0, 239.223486, "release x");
    assert_close(after.1, 138.202159, "release z");
    assert_close(after.2, 656.380675, "release vx");
    assert_close(after.3, 320.985805, "release vz");

    for j in 1..=43 {
        s.step(0.016);
        if j == 1 {
            let b = s.hand.balls.get(bid).expect("step 1 ball");
            assert_close(b.x, 249.673171, "free step 1 x");
            assert_close(b.z, 143.097932, "free step 1 z");
            assert_close(b.vx, 651.145361, "free step 1 vx");
            assert_close(b.vz, 296.985805, "free step 1 vz");
        }
        let alive = s.hand.balls.get(bid).is_some_and(|b| b.mass > 0.0);
        assert_eq!(alive, j < 43, "free step {j} alive mismatch");
    }

    for speed in [460.0, 480.0] {
        let mut s = RefSetup::new(0.0);
        let r = ball_radius_from_mass(500.0);
        let bid = s.hand.balls.make(
            320.0,
            r + 0.1,
            0.0,
            -speed,
            500.0,
            0.0,
            &mut s.drift,
            &mut s.rng,
        );
        s.step(0.016);
        let mass = s.hand.balls.get(bid).map_or(0.0, |b| b.mass);
        if speed == 460.0 {
            assert_close(mass, 500.0, "460 mass");
            assert_eq!(s.drift.crumbs.len(), 0);
            assert_close(s.drift.depth[320], 0.0, "460 depth");
        } else {
            assert_close(mass, 0.0, "480 mass");
            assert_eq!(s.drift.crumbs.len(), 5);
            assert_close(s.drift.depth[320], 8.392729, "480 depth");
        }
    }
}

#[test]
fn appendix_b_snowman_head_scarf_and_base_tug() {
    let mut s = RefSetup::new(0.0);
    s.hand.point(RefVec2::new(0.0, 100.0), true, &mut s.drift);
    let base = s.hand.balls.make(
        320.0,
        ball_radius_from_mass(1300.0),
        0.0,
        0.0,
        1300.0,
        0.0,
        &mut s.drift,
        &mut s.rng,
    );
    let middle = s
        .hand
        .balls
        .make(320.0, 42.0, 0.0, 0.0, 550.0, 0.0, &mut s.drift, &mut s.rng);
    for _ in 0..90 {
        s.step(0.016);
    }
    assert_eq!(s.hand.balls.snowmen().len(), 1);
    assert_eq!(s.hand.balls.get(middle).expect("middle").on, Some(base));
    assert_close(
        s.hand.balls.get(middle).expect("middle").seconds_as_head,
        1.392,
        "middle secondsAsHead",
    );

    let top = s
        .hand
        .balls
        .make(320.0, 60.0, 0.0, 0.0, 250.0, 0.0, &mut s.drift, &mut s.rng);
    for _ in 0..90 {
        s.step(0.016);
    }
    let top_b = s.hand.balls.get(top).expect("top");
    assert_eq!(top_b.on, Some(middle));
    assert!(top_b.has_scarf);
    assert_close(top_b.seconds_as_head, 1.36, "top secondsAsHead");

    let base_z = s.hand.balls.get(base).expect("base").z;
    s.hand
        .point(RefVec2::new(320.0, base_z), true, &mut s.drift);
    s.hand.grab(&mut s.drift, &mut s.rng);
    s.step(0.016);
    assert_eq!(s.hand.balls.held, Some(base));

    s.hand
        .point(RefVec2::new(340.0, base_z), false, &mut s.drift);
    for i in 1..=4 {
        s.step(0.016);
        assert_eq!(
            s.hand.balls.plops.len(),
            usize::from(i == 4),
            "base tug tick {i} plops mismatch"
        );
    }
}

#[test]
fn ball_cap_bursts_oldest_on_thirteenth_body() {
    let mut s = RefSetup::new(0.0);
    let mut ids = Vec::new();
    for k in 0..13 {
        let id = s.hand.balls.make(
            40.0 + (k as f64) * 40.0,
            60.0,
            0.0,
            0.0,
            200.0,
            0.0,
            &mut s.drift,
            &mut s.rng,
        );
        ids.push(id);
    }
    assert_eq!(s.hand.balls.all[0].mass, 0.0, "oldest body must burst");
    let live = s.hand.balls.all.iter().filter(|b| b.mass > 0.0).count();
    assert_eq!(live, 12);
    assert!(s.hand.balls.get(ids[12]).expect("13th ball").mass > 0.0);
}

#[test]
fn s3_2_severity_coefficients_and_continuous_bias_without_reset() {
    assert_eq!(SnowSeverity::Light.coeffs(), (0.50, 0.90, 0.90, 0.50, 0.0));
    assert_eq!(
        SnowSeverity::Ordinary.coeffs(),
        (1.00, 1.00, 1.00, 1.00, 0.0)
    );
    assert_eq!(SnowSeverity::Heavy.coeffs(), (1.75, 1.05, 1.08, 1.75, 0.15));
    assert_eq!(
        SnowSeverity::Blizzard.coeffs(),
        (3.00, 1.10, 1.10, 2.00, 0.40)
    );

    let mut eng = SnowRefEngine::new(80, 24, PlayableBounds::for_viewport(80, 24), 42);
    eng.apply_weather_bias(SnowSeverity::Ordinary, false, 0.1);
    for _ in 0..20 {
        eng.step_16ms(0.016);
    }
    let before_count = eng.flakes.len();
    let sample_xy = (eng.flakes[0].x, eng.flakes[0].y);
    assert!(before_count > 10);

    // Continuously intensify Ordinary -> Blizzard without resetting airborne particles.
    eng.apply_weather_bias(SnowSeverity::Blizzard, false, 0.8);
    assert!(eng.flakes.len() >= before_count);
    assert_eq!(
        (eng.flakes[0].x, eng.flakes[0].y),
        sample_xy,
        "continuous bias change must not reset existing airborne flakes"
    );

    // Turning precipitation Off must not erase airborne flakes immediately; they land naturally.
    let blizzard_count = eng.flakes.len();
    eng.apply_weather_bias(SnowSeverity::Off, false, 0.0);
    assert_eq!(eng.flakes.len(), blizzard_count);
}
