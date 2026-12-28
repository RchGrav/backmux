use super::*;

unsafe extern "C" fn marks(_: u32) -> *const u32 {
    std::ptr::null()
}

fn request() -> Input {
    Input {
        now: 0,
        wind: 0.,
        celsius: f32::NAN,
        rain: 0.,
        snowman: false,
        bar: false,
        names: false,
        local: false,
        thunder: false,
        air: 0,
        sky: [0.; 6],
        borders: std::ptr::null(),
        percent: 100,
        severity: 0,
        snow: true,
        living: false,
        clear: false,
    }
}

#[test]
fn calibrated_rate_is_independent_of_temperature_and_wind() {
    let mut input = request();
    for (level, mult) in [(1, 0.5), (0, 1.), (2, 1.75), (3, 3.)] {
        input.severity = level;
        input.percent = 100;
        let base = Weather::target(&input, 100);
        assert_eq!(base.rate, 100. * mult);
        input.percent = 500;
        input.wind = -0.5;
        input.celsius = 3.;
        let storm = Weather::target(&input, 100);
        assert_eq!(storm.rate, 5. * base.rate);
        assert_eq!(storm.wind, -1.);
        assert_eq!(storm.ambient, 3.);
    }
    input.snow = false;
    assert_eq!(Weather::target(&input, 100).rate, 0.);
}

fn fixture() -> (Scene, Vec<BackmuxCell>) {
    let mut s = Scene::new(
        ViewProfile {
            epoch: 1,
            endpoint_id: 1,
            ..Default::default()
        },
        12,
        40,
        0,
    )
    .unwrap();
    let mut raw = vec![
        BackmuxCell {
            ch: 32,
            width: 1,
            ..Default::default()
        };
        480
    ];
    for c in &mut raw[240..279] {
        c.ch = 65;
    }
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    (s, raw)
}

#[test]
fn reversing_a_front_preserves_stock_and_sleeps_until_source_changes() {
    let (mut s, mut raw) = fixture();
    let mut q = request();
    s.advance(&q).unwrap();
    assert_eq!(s.due, Some(16));
    for frame in 1..=50 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert_eq!(s.current.rate, 20.);
    let before = s.engine.world().pool().total_particles();
    assert!(before > 0);
    q.snow = false;
    s.advance(&q).unwrap();
    assert_eq!(s.current.rate, 20.);
    for frame in 51..=650 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
        if s.due.is_none() {
            break;
        }
    }
    assert_eq!(s.current.rate, 0.);
    assert!(s.engine.world().pool().dormant_count() >= before);
    assert_eq!(s.due, None);
    raw[240].attrs = 1;
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    assert_eq!(s.engine.next_deadline_ns(), None);
    // Choose an occupied support, now that release is column-scoped.
    let pool = s.engine.world().pool();
    let x = pool
        .dormant_page_indices()
        .iter()
        .filter_map(|&i| pool.page(i))
        .find(|page| page.support_row == Some(6) && page.count > 0)
        .expect("parked on text")
        .x[0] as usize;
    assert!(x < 39);
    raw[240 + x].ch = 32;
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    assert!(s.engine.next_deadline_ns().is_some());
    s.advance(&q).unwrap();
    assert_eq!(s.due, Some(q.now + 16));
}

#[test]
fn live_type_returns_after_edit_and_resize() {
    let (mut s, mut raw) = fixture();
    let mut q = request();
    q.snow = false;
    q.living = true;
    s.advance(&q).unwrap();
    assert!(!s.engine.all_active_leases().is_empty());
    raw[255].ch = 66;
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    q.living = false;
    for frame in 1..=50 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert!(s.engine.all_active_leases().is_empty());
    assert_eq!(s.due, None);
    assert_eq!(s.source.cells[255].glyph, GlyphRef::Scalar('B'));
    q.living = true;
    s.advance(&q).unwrap();
    s.sync(15, 32, &raw, &[false; 480], marks, &[]).unwrap();
    assert!(s.engine.all_active_leases().is_empty());
}
#[test]
fn five_times_the_rate_produces_five_times_the_particles() {
    let count = |percent: u16| {
        let (mut s, _) = fixture();
        let mut q = request();
        q.percent = percent;
        for frame in 0..=200 {
            q.now = frame * 16;
            s.advance(&q).unwrap();
        }
        s.engine.world().pool().total_particles()
    };
    let ordinary = count(100);
    let max = count(500);
    eprintln!("3.2s particles at 100% and 500%: {ordinary}, {max}");
    assert!(ordinary > 80);
    assert!(max.abs_diff(5 * ordinary) < 5);
}

#[test]
fn explicit_visual_capture_keeps_the_clean_source_and_ui_intact() {
    let (mut scene, raw) = fixture();
    let mut q = request();
    q.percent = 500;
    for frame in 0..=125 {
        q.now = frame * 16;
        scene.advance(&q).unwrap();
    }
    let mut sink = Sink {
        scene: Some(scene),
        grid: Grid::default(),
        revision: 1,
        presenter: HostOutputSession::new(ViewProfile::default(), PerformancePolicy::Uncapped),
    };
    let mut mask = [false; 480];
    mask[0..40].fill(true);
    sink.grid.update(&raw, None, 40, marks, &mask).unwrap();
    let mut visual = raw.clone();
    capture(&sink, &mut visual);
    assert_eq!(&visual[..40], &raw[..40]);
    assert!(visual.iter().any(|c| (0x2801..=0x28ff).contains(&c.ch)));
    assert!(visual[240..279].iter().all(|c| c.ch == 65));
    assert_eq!(sink.scene.as_ref().unwrap().shadow, raw);
}

#[test]
fn snow_rain_reversal_roll_and_thaw_use_one_world() {
    let (mut s, _) = fixture();
    let mut q = request();
    q.severity = 3;
    for frame in 0..=140 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    let id = s.weather;
    q.snow = false;
    q.rain = 0.55;
    for frame in 141..=191 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert!(s.current.rate > 0. && s.current.rain > 0.);
    q.rain = 0.;
    q.snow = true;
    for frame in 192..=301 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert_eq!(s.current.rain, 0.);
    q.snow = false;
    for _ in 0..900 {
        q.now += 16;
        s.advance(&q).unwrap();
        if s.due.is_none() {
            break;
        }
    }
    assert_eq!(s.due, None);
    assert_eq!(s.weather, id);
    let stock = s.engine.world().pool().dormant_count();
    assert!(stock > 40);
    let mut sink = Sink {
        scene: Some(s),
        grid: Grid::default(),
        revision: 1,
        presenter: HostOutputSession::new(ViewProfile::default(), PerformancePolicy::Uncapped),
    };
    let handle = std::ptr::from_mut(&mut sink).cast();
    unsafe {
        assert!(!bm_scene_pointer(handle, 1, 5, 11, q.now));
        assert!(bm_scene_pointer(handle, 0, 5, 11, q.now));
        for x in 6..25 {
            assert!(bm_scene_pointer(handle, 1, x, 11, q.now));
        }
        assert!(bm_scene_pointer(handle, 2, 25, 11, q.now));
    }
    let mut s = sink.scene.take().unwrap();
    assert!(!s.engine.is_secondary_grabbed());
    assert!(s.engine.world().pool().dormant_count() < stock);
    assert!(s.engine.world().ledger().held_in_entities > 0);
    q.snowman = true;
    s.advance(&q).unwrap();
    assert_eq!(s.engine.snowman_count(), 1);
    q.snowman = false;
    q.celsius = 10.;
    for _ in 0..1400 {
        q.now += 16;
        s.advance(&q).unwrap();
        if s.due.is_none() {
            break;
        }
    }
    assert_eq!(s.engine.snowball_count(), 0);
    assert_eq!(s.engine.world().pool().total_particles(), 0);
    assert_eq!(s.due, None);
    assert!(s.engine.world().ledger().verify_closure());
}

#[test]
fn many_scattered_edits_produce_one_ordered_batch_with_every_changed_span() {
    let (mut scene, mut raw) = fixture();
    for y in 0..12 {
        for x in [1, 5, 24] {
            raw[y * 40 + x].ch = 'Z' as u32;
        }
    }
    scene.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    assert_eq!(scene.changes.len(), 36);
    for (y, op) in scene.changes.iter().enumerate() {
        let SemanticOp::WriteRun { revision, run, .. } = op else {
            panic!("unexpected source change")
        };
        assert_eq!(usize::from(run.row), y / 3);
        assert_eq!(run.col_start, [1, 5, 24][y % 3]);
        assert_eq!(run.col_end, run.col_start + 1);
        assert_eq!(*revision, scene.revision);
    }
    raw[0].fg = [1, 2, 3];
    scene.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    assert!(scene.changes.is_empty());
}

#[test]
fn reports_drive_environment_without_duplicate_plan_precipitation() {
    let (mut scene, _) = fixture();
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
    assert_eq!(scene.engine.world().pool().total_particles(), 0);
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
    assert_eq!(scene.engine.world().pool().total_particles(), 0);
    q.local = false;
    q.rain = 0.;
    scene.advance(&q).unwrap();
    let report = scene.engine.environment_report();
    assert_eq!(report.snow_severity, SnowSeverity::Off);
    assert_eq!(report.thunder_intensity, 0.);
    assert_eq!(report.rain_flux, 0.);
    assert!(scene.engine.environment_stock().airborne_raindrops > 0);
}

#[test]
fn geometry_hover_and_updraft_reach_the_engine() {
    let (scene, mut raw) = fixture();
    let mut sink = Sink {
        scene: Some(scene),
        grid: Grid::default(),
        revision: 1,
        presenter: HostOutputSession::new(ViewProfile::default(), PerformancePolicy::Uncapped),
    };
    let handle = std::ptr::from_mut(&mut sink).cast();
    let mut mask = [false; 480];
    let mut grid = [0u8; 440];
    mask[84] = true;
    grid[84] = 1;
    raw[84].ch = '│' as u32;
    let mut q = request();
    q.local = true;
    q.borders = grid.as_ptr();
    q.bar = true;
    q.names = true;
    unsafe {
        assert!(bm_scene_prepare(
            handle,
            &q,
            12,
            40,
            raw.as_ptr(),
            mask.as_ptr(),
            marks
        ));
        assert!(!bm_scene_pointer(handle, 3, 2, 8, 20));
        assert!(!bm_scene_pointer(handle, 3, 24, 5, 40));
        environment::bm_scene_scroll(handle, -1, 10, 0, 12, 6);
        q.now = 48;
        assert!(bm_scene_prepare(
            handle,
            &q,
            12,
            40,
            raw.as_ptr(),
            mask.as_ptr(),
            marks
        ));
    }
    let scene = sink.scene.unwrap();
    assert_eq!(
        scene.engine.ground_bounds(),
        PlayableBounds::new(1, 11, 0, 40)
    );
    assert!(scene.source.cells[84]
        .semantic
        .contains(SemanticFlags::DIVIDER));
    assert!(scene.source.chrome[84]
        .semantic
        .contains(SemanticFlags::PROTECTED_CHROME));
    let stock = scene.engine.environment_stock();
    assert!(stock.updraft_energy > 0.);
    assert!(stock.wake_count > 0);
}
