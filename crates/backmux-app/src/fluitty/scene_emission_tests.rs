//! Weather emission and shared particle accounting.
use super::*;

#[test]
fn calibrated_rate_is_independent_of_temperature_and_wind() {
    let mut input = request();
    for (level, mult) in [(1, 0.5), (0, 1.), (2, 1.75), (3, 3.)] {
        input.severity = level;
        input.percent = 100;
        let base = input.report();
        assert_eq!(base.snow_severity.coeffs().0, mult);
        input.percent = 500;
        input.wind = -0.5;
        input.celsius = 3.;
        let storm = input.report();
        assert_eq!(storm.precip_rate_scale, 5. * base.precip_rate_scale);
        assert_eq!(storm.wind_x, -0.5);
        assert_eq!(storm.ambient_c, 3.);
    }
    input.snow = false;
    assert_eq!(input.report().precip_rate_scale, 0.);
}

#[test]
fn five_times_the_rate_produces_five_times_the_particles() {
    let count = |percent: u16| {
        let (mut s, _) = fixture();
        let mut q = request();
        // Measure the public live stock on a 100x30 terminal.
        s.sync(
            30,
            100,
            &vec![
                BackmuxCell {
                    width: 1,
                    ..Default::default()
                };
                3000
            ],
            &[false; 3000],
            marks,
            &[],
        )
        .unwrap();
        q.percent = percent;
        for frame in 0..=200 {
            q.now = frame * 16;
            s.advance(&q).unwrap();
        }
        s.engine.environment_stock().airborne_flakes
    };
    let ordinary = count(100);
    let max = count(500);
    eprintln!("3.2s particles at 100% and 500%: {ordinary}, {max}");
    assert!(ordinary > 80);
    assert!(max.abs_diff(5 * ordinary) < 5);
}

#[test]
fn reports_drive_environment_without_duplicate_plan_precipitation() {
    let (mut scene, _) = fixture();
    // Unified FluiTTY stores weather in the shared particle pool. Every
    // live lane must belong to the drive, with no second emission plan.
    let check_stock = |s: &Scene| {
        let stock = s.engine.environment_stock();
        assert_eq!(
            s.engine.world().pool().total_particles(),
            stock.airborne_flakes + stock.airborne_raindrops
        );
        assert!(s.engine.world().instances().is_empty());
    };
    let mut q = request();
    q.local = true;
    q.celsius = -6.;
    q.wind = -0.3;
    q.severity = 3;
    for frame in 0..=150 {
        q.now = frame * 16;
        scene.advance(&q).unwrap();
    }
    let snow = scene.engine.environment_stock();
    assert!(snow.airborne_flakes > 0);
    assert_eq!(scene.engine.environment_report().wind_x, -0.3);
    check_stock(&scene);
    q.snow = false;
    q.rain = 0.8;
    q.celsius = 16.;
    q.thunder = true;
    scene.advance(&q).unwrap();
    assert_eq!(
        scene.engine.environment_stock().airborne_flakes,
        snow.airborne_flakes
    );
    let mut lightning = false;
    for _ in 0..250 {
        q.now += 16;
        scene.advance(&q).unwrap();
        lightning |= scene.engine.environment_stock().active_lightning_segments > 0;
    }
    assert!(lightning);
    assert!(scene.engine.environment_stock().airborne_raindrops > 0);
    check_stock(&scene);
    q.local = false;
    q.rain = 0.;
    scene.advance(&q).unwrap();
    assert!(scene.engine.environment_stock().airborne_raindrops > 0);
    for _ in 0..100 {
        q.now += 16;
        scene.advance(&q).unwrap();
    }
    let report = scene.engine.environment_report();
    assert_eq!(report.snow_severity, SnowSeverity::Off);
    assert_eq!(report.thunder_intensity, 0.);
    assert_eq!(report.rain_flux, 0.);
}

#[test]
fn blizzard_enters_below_the_protected_name_bar() {
    let (mut s, _) = fixture();
    let mut q = request();
    q.names = true;
    q.bar = true;
    q.severity = 3;
    q.wind = 0.85;
    q.inhabitants = false;
    let raw = vec![
        BackmuxCell {
            width: 1,
            flags: 3,
            ..Default::default()
        };
        3000
    ];
    let mut mask = [false; 3000];
    mask[..100].fill(true);
    mask[2900..].fill(true);
    s.commit_source(&q, &[], 30, 100, &raw, &mask, marks, &[], None)
        .unwrap();
    for frame in 0..=312 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    s.engine.flush_canvas();
    let result = s
        .engine
        .compose_cells(Some(0), 30, 100, &s.source.cells, &[], None);
    let flakes = result[100..2800]
        .iter()
        .filter(|c| matches!(c.glyph, GlyphRef::Scalar('\u{2801}'..='\u{28ff}')))
        .count();
    assert!(flakes >= 250, "only {flakes} sky cells under name bar");
}
