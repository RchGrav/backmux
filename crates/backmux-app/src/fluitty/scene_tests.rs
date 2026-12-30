use super::*;
#[path = "scene_tests/handoff.rs"]
mod handoff;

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
        views: std::ptr::null(),
        view_count: 0,
        display: std::ptr::null(),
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
    for frame in 1..=110 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert_eq!(s.engine.environment_report().precip_rate_scale, 1.);
    let before = s.engine.environment_stock().airborne_flakes;
    assert!(before > 0);
    q.snow = false;
    s.advance(&q).unwrap();
    assert_eq!(s.engine.environment_report().precip_rate_scale, 1.);
    for frame in 111..=1400 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
        if s.due.is_none() {
            break;
        }
    }
    assert_eq!(s.engine.environment_report().precip_rate_scale, 0.);
    assert!(s.engine.environment_stock().ledge_cap_mass > 0.);
    assert_eq!(s.due, None);
    raw[240].attrs = 1;
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    assert_eq!(s.engine.next_deadline_ns(), None);
    // Remove the entire ledge so this does not depend on particle ordering.
    for c in &mut raw[240..279] {
        c.ch = 32;
    }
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
    for frame in 1..=110 {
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
    assert_eq!(raw[240].ch, 65);
    assert!(raw.iter().all(|c| matches!(c.ch, 32 | 65)));
}

fn settled_front() -> (Sink, Input, f64) {
    let (mut s, _) = fixture();
    let mut q = request();
    q.severity = 3;
    for frame in 0..=140 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    let age = s.engine.checkpoint_environment().sim_time_s;
    q.snow = false;
    q.rain = 0.55;
    for frame in 141..=191 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert!(
        s.engine.environment_report().mixed_rain_snow > 0.
            && s.engine.environment_report().mixed_rain_snow < 1.
    );
    q.rain = 0.;
    q.snow = true;
    for frame in 192..=301 {
        q.now = frame * 16;
        s.advance(&q).unwrap();
    }
    assert_eq!(s.engine.environment_report().rain_flux, 0.);
    q.snow = false;
    for _ in 0..900 {
        q.now += 16;
        s.advance(&q).unwrap();
        if s.due.is_none() {
            break;
        }
    }
    assert_eq!(s.due, None);
    assert!(s.engine.checkpoint_environment().sim_time_s > age);
    let stock = s.engine.environment_stock().drift_mass;
    assert!(stock > 40.);
    let sink = Sink {
        scene: Some(s),
        grid: Grid::default(),
        revision: 1,
        presenter: HostOutputSession::new(ViewProfile::default(), PerformancePolicy::Uncapped),
    };
    (sink, q, stock)
}

#[test]
fn queued_press_uses_down_location_and_releases_outside() {
    let (mut sink, mut q, stock) = settled_front();
    let handle = std::ptr::from_mut(&mut sink).cast();
    // SAFETY: the test owns the sink across these synchronous calls.
    unsafe {
        assert!(!bm_scene_pointer(handle, 0, 5, 0, q.now));
        let e = &sink.scene.as_ref().unwrap().engine;
        assert!(!e.is_secondary_grabbed());
        assert_eq!(e.next_deadline_ns(), None);
        assert!(!bm_scene_pointer(handle, 3, 35, 0, q.now));
    }
    for _ in 0..3 {
        q.now += 16;
        sink.scene.as_mut().unwrap().advance(&q).unwrap();
    }
    // The last hover was in the sky. Deliver all three reports before
    // the next tick, as happens when a terminal coalesces SGR input.
    unsafe {
        assert!(bm_scene_pointer(handle, 0, 5, 11, q.now));
        assert!(bm_scene_pointer(handle, 1, 25, 11, q.now + 6));
        assert!(bm_scene_pointer(handle, 2, 41, 13, q.now + 12));
        assert!(!bm_scene_pointer(handle, 1, 25, 11, q.now + 13));
    }
    let s = sink.scene.as_mut().unwrap();
    assert!(!s.engine.is_secondary_grabbed());
    assert_eq!(s.engine.environment_stock().drift_mass, stock);
    for _ in 0..3 {
        q.now += 16;
        s.advance(&q).unwrap();
    }
    assert!(s.engine.held_body().is_none());
    assert!(s.engine.environment_stock().drift_mass < stock);
    assert!(s.engine.environment_stock().snowball_mass > 0.);
}

#[test]
fn snow_rain_reversal_roll_and_thaw_use_one_world() {
    let (mut sink, mut q, stock) = settled_front();
    // First press without hover. Roll left so the ball clears the
    // snowman spawn column before checking the three-tier stack.
    let handle = std::ptr::from_mut(&mut sink).cast();
    unsafe {
        assert!(!bm_scene_pointer(handle, 1, 25, 11, q.now));
        assert!(bm_scene_pointer(handle, 0, 25, 11, q.now));
        for x in (6..25).rev() {
            q.now += 16;
            sink.scene.as_mut().unwrap().advance(&q).unwrap();
            assert!(bm_scene_pointer(handle, 1, x, 11, q.now));
        }
        q.now += 16;
        assert!(bm_scene_pointer(handle, 2, 5, 11, q.now));
    }
    let mut s = sink.scene.take().unwrap();
    assert!(!s.engine.is_secondary_grabbed());
    // Consume the queued release through the normal frame clock.
    for _ in 0..3 {
        q.now += 16;
        s.advance(&q).unwrap();
    }
    assert!(s.engine.environment_stock().drift_mass < stock);
    assert!(s.engine.environment_stock().snowball_mass > 0.);
    q.snowman = true;
    s.advance(&q).unwrap();
    assert_eq!(s.engine.snowman_count(), 1);
    q.snowman = false;
    q.celsius = 10.;
    // The full-size base weighs 2500 units, melting at 26 units/s at 10 C.
    for _ in 0..9000 {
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
        assert_eq!(revision.pane_id, scene.revision.pane_id);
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
    assert!(mask[84]);
    let stock = scene.engine.environment_stock();
    assert!(stock.updraft_energy > 0.);
    assert!(stock.wake_count > 0);
}

#[test]
fn revisions_isolate_adjacent_panes_and_retire_moved_geometry() {
    let (mut s, mut raw) = fixture();
    let mut views = [
        View {
            id: 7,
            rows: 12,
            cols: 20,
            ..Default::default()
        },
        View {
            id: 9,
            col: 20,
            rows: 12,
            cols: 20,
            ..Default::default()
        },
    ];
    let sync = |s: &mut Scene, v: &[View], r: &[BackmuxCell]| {
        s.sync_views(v, 12, 40, r, &[false; 480], marks, &[], None)
            .unwrap()
    };
    sync(&mut s, &views, &raw);
    let revision = s.revision;
    sync(&mut s, &views, &raw);
    assert_eq!(s.revision, revision);
    raw[19].ch = 66;
    raw[20].ch = 67;
    views[0].generation += 1;
    views[1].generation += 2;
    sync(&mut s, &views, &raw);
    assert_eq!(s.changes.len(), 2);
    for (op, (id, generation, col)) in s.changes.iter().zip([(7, 1, 19), (9, 2, 20)]) {
        let SemanticOp::WriteRun { revision, run, .. } = op else {
            panic!("missing write")
        };
        assert_eq!((revision.pane_id, revision.commit_seq), (id, generation));
        assert_eq!((run.col_start, run.col_end), (col, col + 1));
    }
    // Exercise sparse damage after a full two-pane snapshot. Adjacent
    // unchanged ink is consumed without becoming a source mutation.
    s.dirty.extend([18, 19, 20]);
    raw[19].ch = 68;
    views[0].generation += 1;
    sync(&mut s, &views, &raw);
    assert_eq!(s.changes.len(), 1);
    assert_eq!(s.source.cells[19].glyph, GlyphRef::Scalar('D'));
    assert_eq!(s.source.cells[20].glyph, GlyphRef::Scalar('C'));
    let epoch = s.layout_seq;
    views[1].col = 0;
    raw[19].ch = 32;
    sync(&mut s, &views[1..], &raw);
    assert_eq!(s.layout_seq, epoch + 1);
    assert_eq!(s.source.cells[19].glyph, GlyphRef::Blank);
    assert_eq!(s.views.len(), 1);
}

#[test]
fn composed_ansi_restores_latest_edit_once_on_resize_with_original_colors() {
    thread_local! {static OUTPUT:std::cell::RefCell<Vec<u8>>=const {std::cell::RefCell::new(Vec::new())};}
    unsafe extern "C" fn collect(_: *mut c_void, data: *const c_void, n: usize) -> i32 {
        // SAFETY: the synchronous writer receives exactly n bytes.
        OUTPUT.with(|b| {
            b.borrow_mut()
                .extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast::<u8>(), n) })
        });
        0
    }
    let (scene, mut raw) = fixture();
    let mut sink = Sink {
        scene: Some(scene),
        grid: Grid::default(),
        revision: 0,
        presenter: HostOutputSession::new(
            ViewProfile {
                epoch: 1,
                endpoint_id: 1,
                ..Default::default()
            },
            PerformancePolicy::Uncapped,
        ),
    };
    let emit = |sink: &mut Sink, raw: &[BackmuxCell], rows, cols, prev: *const BackmuxCell| {
        let mut h = std::ptr::from_mut(sink).cast();
        // SAFETY: the handle already exists and all 480 cells are borrowed synchronously.
        assert_eq!(
            unsafe {
                bm_present_frame(
                    &mut h,
                    raw.as_ptr(),
                    prev,
                    [false; 480].as_ptr(),
                    [0; 480].as_ptr(),
                    [rows, cols, 0, 0].as_ptr(),
                    [0; 10].as_ptr(),
                    b"".as_ptr(),
                    0,
                    marks,
                    collect,
                    std::ptr::null_mut(),
                    false,
                    std::ptr::null(),
                )
            },
            0
        );
        OUTPUT.with(|b| String::from_utf8(b.take()).unwrap())
    };
    raw[255].flags = 4;
    raw[255].fg_idx = 42;
    raw[255].bg = [12, 34, 56];
    raw[255].ch = 'Q' as u32;
    assert!(emit(&mut sink, &raw, 12, 40, std::ptr::null()).contains('Q'));
    let mut q = request();
    q.snow = false;
    q.living = true;
    let s = sink.scene.as_mut().unwrap();
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    s.advance(&q).unwrap();
    assert!(!s.engine.all_active_leases().is_empty());
    emit(&mut sink, &raw, 12, 40, raw.as_ptr());
    let prev = raw.clone();
    raw[255].ch = 'Z' as u32;
    sink.scene
        .as_mut()
        .unwrap()
        .sync(12, 40, &raw, &[false; 480], marks, &[])
        .unwrap();
    emit(&mut sink, &raw, 12, 40, prev.as_ptr());
    let s = sink.scene.as_mut().unwrap();
    s.sync(15, 32, &raw, &[false; 480], marks, &[]).unwrap();
    assert!(s.engine.all_active_leases().is_empty());
    let out = emit(&mut sink, &raw, 15, 32, std::ptr::null());
    assert_eq!(out.matches('Z').count(), 1);
    assert!(!out.contains('Q'));
    assert!(out.contains(";38;5;42;48;2;12;34;56mZ"), "{out:?}");
    assert!(!emit(&mut sink, &raw, 15, 32, raw.as_ptr()).contains('Z'));
}
