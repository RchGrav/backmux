//! T1 (#188) presentation-rate invariance & E5 (#195) global visibility toggle tests.
use super::*;

unsafe extern "C" fn marks(_: u32) -> *const u32 {
    std::ptr::null()
}

fn base_input(now: i64) -> Input {
    Input {
        now,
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
        hidden: false,
    }
}

fn make_scene(uncapped: bool) -> (Scene, Vec<BackmuxCell>) {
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
    s.uncapped = uncapped;
    let mut raw = vec![
        BackmuxCell {
            ch: 32,
            width: 1,
            ..Default::default()
        };
        480
    ];
    for c in &mut raw[240..279] {
        c.ch = b'A' as u32;
    }
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    (s, raw)
}

#[test]
fn t1_600ms_timeline_never_accelerates_under_30_60_144_or_uncapped_plus_pointer_flood() {
    let run_rate = |step_ms: i64, uncapped: bool, same_ms_flood: usize| -> u64 {
        let (mut scene, _raw) = make_scene(uncapped);
        let mut inp = base_input(0);
        inp.snow = false;
        inp.living = true;
        scene.advance(&inp).unwrap();
        inp.living = false;
        let mut now = 0i64;
        while now < 600 {
            now = (now + step_ms).min(600);
            inp.now = now;
            scene.advance(&inp).unwrap();
            for _ in 0..same_ms_flood {
                // Repeated uncapped / pointer-flood repaints at identical wall time
                // MUST NEVER inject synthetic 16 ms simulation steps.
                scene.advance(&inp).unwrap();
            }
        }
        scene.engine.world().primary_clock().sim_time_ns()
    };

    let sim_30 = run_rate(33, false, 0);
    let sim_60 = run_rate(16, false, 0);
    let sim_144 = run_rate(7, false, 0);
    let sim_uncapped_1khz = run_rate(1, true, 0);
    let sim_uncapped_flood = run_rate(1, true, 8);

    // Every presentation rate over 600 ms of wall clock must advance <= 600 ms of
    // simulation time (within 1 tick = 16 ms of 592..=600 ms), NEVER accelerating
    // 600 ms into < 60 ms.
    for (label, sim_ns) in [
        ("30Hz", sim_30),
        ("60Hz", sim_60),
        ("144Hz", sim_144),
        ("uncapped-1kHz", sim_uncapped_1khz),
        ("uncapped-flood", sim_uncapped_flood),
    ] {
        assert!(
            (560_000_000..=600_000_000).contains(&sim_ns),
            "{label} drifted outside 600 ms simulation window: {sim_ns} ns"
        );
    }
    assert_eq!(
        sim_uncapped_1khz, sim_uncapped_flood,
        "zero-dt uncapped pointer flood must not change simulation time"
    );
}

#[test]
fn e5_end_precipitation_hide_effects_and_clear_scene_have_distinct_semantics() {
    thread_local! {
        static OUT: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    unsafe extern "C" fn collect(_: i32, data: *const c_void, n: usize) -> i32 {
        OUT.with(|b| {
            b.borrow_mut()
                .extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast::<u8>(), n) })
        });
        0
    }

    let (scene, raw) = make_scene(false);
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
    let present = |sink: &mut Sink, prev: *const BackmuxCell| {
        let mut h = std::ptr::from_mut(sink).cast();
        assert_eq!(
            unsafe {
                bm_present_frame(
                    &mut h,
                    raw.as_ptr(),
                    prev,
                    [false; 480].as_ptr(),
                    [0; 480].as_ptr(),
                    [12, 40, 0, 0].as_ptr(),
                    [0; 10].as_ptr(),
                    b"".as_ptr(),
                    0,
                    marks,
                    collect,
                    std::ptr::null(),
                )
            },
            0
        );
        OUT.with(|b| String::from_utf8(b.take()).unwrap())
    };
    let has_braille = |s: &str| s.chars().any(|c| ('\u{2800}'..='\u{28FF}').contains(&c));

    // Accumulate real snow stock under blizzard.
    let mut inp = base_input(0);
    inp.severity = 3;
    inp.wind = 0.85;
    inp.snowman = true;
    for t in (0..=1600).step_by(16) {
        inp.now = t;
        inp.snowman = t == 0;
        sink.scene.as_mut().unwrap().advance(&inp).unwrap();
    }
    let initial_present = present(&mut sink, std::ptr::null());
    assert!(
        has_braille(&initial_present),
        "visible snow/snowman must emit Braille FX"
    );
    let stock_before_end = sink.scene.as_ref().unwrap().engine.snowman_count();
    assert!(stock_before_end > 0);

    // 1. Ctrl-Space e o ("End precipitation"): stop emission, keep natural settling & stock.
    inp.snow = false;
    inp.now = 1616;
    sink.scene.as_mut().unwrap().advance(&inp).unwrap();
    assert_eq!(inp.report().precip_rate_scale, 0.0);
    assert_eq!(
        sink.scene.as_ref().unwrap().engine.snowman_count(),
        stock_before_end,
        "End precipitation must preserve accumulated stock"
    );

    // 2. Ctrl-Space e v ("Hide effects"): immediately hides FX without wiping stock.
    inp.hidden = true;
    inp.now = 1632;
    sink.scene.as_mut().unwrap().advance(&inp).unwrap();
    let hide_flush = present(&mut sink, raw.as_ptr());
    assert!(
        !has_braille(&hide_flush),
        "hiding effects must flush clean native cells with no new Braille"
    );
    assert!(
        !hide_flush.is_empty(),
        "hiding effects must actively erase previously shown FX cells"
    );
    // Subsequent hidden frames emit zero FX bytes and capture skips FX.
    inp.now = 1648;
    sink.scene.as_mut().unwrap().advance(&inp).unwrap();
    let steady_hidden = present(&mut sink, raw.as_ptr());
    assert!(
        steady_hidden.is_empty(),
        "steady hidden frame with unchanged native grid must emit 0 bytes"
    );
    let mut cap = raw.clone();
    capture(&sink, &mut cap);
    assert!(
        cap.iter().all(|c| !(0x2800..=0x28FF).contains(&c.ch)),
        "capture while hidden must not composite FX"
    );
    assert_eq!(
        sink.scene.as_ref().unwrap().engine.snowman_count(),
        stock_before_end,
        "hiding effects must NOT wipe physical stock"
    );

    // 3. Toggle Ctrl-Space e v back ("Show effects"): intact stock immediately returns.
    inp.hidden = false;
    inp.now = 1664;
    sink.scene.as_mut().unwrap().advance(&inp).unwrap();
    let unhide_flush = present(&mut sink, raw.as_ptr());
    assert!(
        has_braille(&unhide_flush),
        "unhiding effects must restore intact physical snow immediately"
    );
    assert_eq!(
        sink.scene.as_ref().unwrap().engine.snowman_count(),
        stock_before_end
    );

    // 4. Ctrl-Space e x ("Clear scene"): drops the scene cleanly.
    inp.clear = true;
    inp.now = 1680;
    let h: *mut c_void = std::ptr::from_mut(&mut sink).cast();
    assert!(unsafe {
        bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), [false; 480].as_ptr(), marks)
    });
    assert!(sink.scene.is_none(), "Clear scene must destroy the scene");
}

#[test]
fn t2_scene_opt_in_sidecar_is_zero_bytes_when_detached_and_writes_fbeh_when_attached() {
    let dir = std::env::temp_dir().join(format!(
        "backmux-scene-fbeh-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pinot_dir = dir.join("live.pinot");

    // 1. Default Scene is Detached: advancing weather & environment writes 0 behavioral bytes.
    let (mut scene, _raw) = make_scene(false);
    let mut inp = base_input(0);
    inp.severity = 2;
    inp.wind = 0.5;
    scene.advance(&inp).unwrap();
    inp.now = 16;
    scene.advance(&inp).unwrap();
    assert_eq!(scene.sidecar.bytes_written(), 0);
    assert!(!behavior_sidecar::sidecar_path_for_pinot(&pinot_dir).exists());

    // 2. Attach opt-in sidecar: writes StreamStart + accepted EnvironmentValue records to .fbeh!
    let start_pkt = scene
        .attach_behavior_sidecar(Some(&pinot_dir), 321, 1, 2)
        .unwrap();
    assert!(start_pkt.is_some());
    inp.now = 32;
    inp.wind = 0.8;
    scene.advance(&inp).unwrap();
    inp.now = 48;
    scene.advance(&inp).unwrap();
    let bytes_attached = scene.sidecar.bytes_written();
    assert!(bytes_attached > 0);
    let fbeh_path = behavior_sidecar::sidecar_path_for_pinot(&pinot_dir);
    assert!(fbeh_path.exists());
    let decoded =
        behavior_sidecar::decode_sidecar_chunks(&std::fs::read(&fbeh_path).unwrap()).unwrap();
    assert!(
        decoded.len() >= 2,
        "expected StreamStart + at least one EnvironmentValue record, got {}",
        decoded.len()
    );
    assert!(matches!(
        decoded[0].record,
        behavior_sidecar::SidecarRecord::StreamStart {
            session_id: 321,
            ..
        }
    ));
    // Verify live MultiplexPacket queue retains flushed packets (never discarded!)
    // and can be drained cleanly into LiveBehaviorSync.
    let mut drained = 0usize;
    while let Some(pkt) = scene.drain_behavior_packet() {
        assert!(!pkt.body.is_empty());
        drained += 1;
    }
    assert!(drained >= 2, "expected >= 2 queued live FBEH v1 packets");

    // 3. Detach: subsequent advances write 0 additional behavioral bytes.
    scene.detach_behavior_sidecar();
    let before = std::fs::metadata(&fbeh_path).unwrap().len();
    inp.now = 64;
    inp.wind = 0.1;
    scene.advance(&inp).unwrap();
    assert_eq!(std::fs::metadata(&fbeh_path).unwrap().len(), before);
    assert_eq!(scene.sidecar.bytes_written(), 0);

    let _ = std::fs::remove_dir_all(&dir);
}
