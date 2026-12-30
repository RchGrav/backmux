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
        protection: std::ptr::null(),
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
    unsafe extern "C" fn collect(_: *mut c_void, data: *const c_void, n: usize) -> i32 {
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
                    std::ptr::null_mut(),
                    false,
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

#[test]
fn t3_host_ffi_live_drain_sync_checkpoint_seek_and_player_playback_end_to_end() {
    use scene_behavior::*;
    use std::ffi::CString;
    let dir = std::env::temp_dir().join(format!(
        "backmux-host-e2e-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pinot_path = dir.join("session.pinot");
    let pinot_cstr = CString::new(pinot_path.to_str().unwrap()).unwrap();
    let fbeh_path = behavior_sidecar::sidecar_path_for_pinot(&pinot_path);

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
    let h: *mut c_void = std::ptr::from_mut(&mut sink).cast();
    let chrome = [false; 480];

    // 1. Default Detached host path: 0 behavioral bytes, drain returns 0, status = -1.
    let mut inp = base_input(0);
    inp.severity = 2;
    inp.wind = 0.4;
    inp.snowman = true;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    assert_eq!(
        unsafe { bm_scene_behavior_drain_packet(h, std::ptr::null_mut(), 0) },
        0
    );
    assert_eq!(
        unsafe {
            bm_scene_behavior_status(
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        },
        -1
    );
    assert!(!fbeh_path.exists());

    // 2. Opt-in attach via real C FFI + initial checkpoint + live env/pointer/thaw updates.
    assert!(unsafe { bm_scene_behavior_attach(h, pinot_cstr.as_ptr(), 777, 1, 1) });
    assert!(unsafe { bm_scene_behavior_checkpoint(h, false) });

    inp.snowman = false;
    inp.now = 16;
    inp.wind = 0.75;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    inp.now = 32;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    let _ = unsafe { bm_scene_pointer(h, 3, 20, 8, 36) };

    inp.now = 48;
    inp.celsius = 9.0; // irreversible thaw transition after checkpoint 0
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    inp.now = 64;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    assert!(unsafe { bm_scene_behavior_checkpoint(h, false) });

    inp.now = 80;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });

    // 3. Peek-first non-truncating drain + real production ingest into LiveBehaviorSync
    //    AND parallel replay into a fresh follower HostEngineSession.
    let mut follower_sync = behavior_sync::LiveBehaviorSync::new(777, 1, 256, 8);
    let mut follower_session = HostEngineSession::new(
        1,
        ViewProfile {
            epoch: 1,
            endpoint_id: 1,
            rows: 12,
            cols: 40,
            ..Default::default()
        },
        WorldConfig::default(),
    )
    .unwrap();
    let mut drained_packets = 0usize;
    loop {
        let peek = unsafe { bm_scene_behavior_drain_packet(h, std::ptr::null_mut(), 0) };
        if peek == 0 {
            break;
        }
        // Too-small buffer MUST return full packet length without popping!
        let mut tiny = [0u8; 4];
        assert_eq!(
            unsafe { bm_scene_behavior_drain_packet(h, tiny.as_mut_ptr(), tiny.len()) },
            peek
        );
        let mut buf = vec![0u8; peek];
        assert_eq!(
            unsafe { bm_scene_behavior_drain_packet(h, buf.as_mut_ptr(), buf.len()) },
            peek
        );
        assert!(unsafe { bm_scene_behavior_ingest_live(h, buf.as_ptr(), buf.len(), u64::MAX) });
        let pkt = behavior_sidecar::MultiplexPacket {
            channel_id: 1,
            session_id: 777,
            stream_epoch: 1,
            body: buf,
        };
        follower_sync.ingest_packet(&pkt).unwrap();
        drained_packets += 1;
    }
    assert!(
        drained_packets >= 5,
        "expected StreamStart + 2 checkpoints + env/pointer packets, got {drained_packets}"
    );
    let (applied, _ticks) = follower_sync
        .apply_contiguous_to_session(&mut follower_session, 64_000_000)
        .unwrap();
    assert!(applied >= 2, "follower must apply live behavioral inputs");

    // Live sync status must be Synced (0), and forward/reverse seek cuts must succeed.
    let mut beh_ns = 0u64;
    let status = unsafe {
        bm_scene_behavior_status(h, &mut beh_ns, std::ptr::null_mut(), std::ptr::null_mut())
    };
    assert_eq!(status, 0, "expected LiveSyncStatus::Synced");
    assert!(beh_ns > 0);

    let mut cp_ns_fwd = 0u64;
    let mut suf_fwd = 0usize;
    assert!(unsafe { bm_scene_behavior_seek(h, beh_ns, &mut cp_ns_fwd, &mut suf_fwd) });
    assert!(cp_ns_fwd <= beh_ns);
    let mut cp_ns_rev = 0u64;
    let mut suf_rev = 0usize;
    assert!(unsafe { bm_scene_behavior_seek(h, 0, &mut cp_ns_rev, &mut suf_rev) });
    assert_eq!(cp_ns_rev, 0);

    // 4. Playback consumer FFI (`bm_behavior_player_*`): disabled -> NULL; enabled -> forward & reverse seek!
    assert!(unsafe { bm_behavior_player_open(pinot_cstr.as_ptr(), false) }.is_null());
    let player = unsafe { bm_behavior_player_open(pinot_cstr.as_ptr(), true) };
    assert!(!player.is_null(), "opt-in playback must load .fbeh sidecar");
    let mut pl_cp = 0u64;
    let mut pl_suf = 0usize;
    assert!(unsafe { bm_behavior_player_seek(player, beh_ns, &mut pl_cp, &mut pl_suf) });
    assert_eq!(pl_cp, cp_ns_fwd);
    assert!(unsafe { bm_behavior_player_seek(player, 0, &mut pl_cp, &mut pl_suf) });
    assert_eq!(pl_cp, 0);
    unsafe { bm_behavior_player_drop(player) };

    // 5. Detach: subsequent prepare writes 0 new bytes and queues 0 packets.
    unsafe { bm_scene_behavior_detach(h) };
    let size_after_detach = std::fs::metadata(&fbeh_path).unwrap().len();
    inp.now = 96;
    inp.wind = 0.9;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    inp.now = 112;
    assert!(unsafe { bm_scene_prepare(h, &inp, 12, 40, raw.as_ptr(), chrome.as_ptr(), marks) });
    assert_eq!(
        std::fs::metadata(&fbeh_path).unwrap().len(),
        size_after_detach
    );
    assert_eq!(
        unsafe { bm_scene_behavior_drain_packet(h, std::ptr::null_mut(), 0) },
        0
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t3_real_checkpoint_continuation() {
    let (mut scene, _) = make_scene(false);
    let mut input = base_input(0);
    input.severity = 3;
    input.wind = 1.;
    for t in (0..=4192).step_by(16) {
        input.now = t;
        if t >= 2400 {
            input.wind = 0.;
        }
        scene.advance(&input).unwrap();
    }
    let cp = scene.engine.capture_checkpoint(
        1,
        BoundaryCutPhase::PostBoundaryInput,
        vec![scene.revision],
    );
    assert_eq!((cp.cut_ns, cp.cut_tick), (4_192_000_000, 262));
    let (mut follower, _) = make_scene(false);
    follower.engine.restore_checkpoint(&cp).unwrap();
    follower.engine.flush_canvas();
    for _ in 0..5 {
        assert_eq!(
            scene.engine.simulation_digest(),
            follower.engine.simulation_digest()
        );
        let render = |s: &Scene| {
            s.engine
                .compose_cells(Some(0), 12, 40, &scene.source.cells, &[], None)
        };
        assert_eq!(render(&scene), render(&follower));
        scene.engine.step_ns(16_000_000);
        follower.engine.step_ns(16_000_000);
    }
}

#[cfg(feature = "web")]
#[test]
fn browser_projection_replays_real_sidecar_and_rejects_invalid_cuts() {
    let (mut scene, _) = make_scene(false);
    let mut input = base_input(0);
    input.severity = 3;
    input.snowman = true;
    input.wind = -0.85;
    scene.advance(&input).unwrap();
    scene
        .engine
        .handle_pointer_event_timed(false, PointerPhase::Move, 8., 6., 12);
    assert_eq!(scene.engine.world().material_state().queue.pending_len(), 1);
    scene.attach_behavior_sidecar(None, 42, 1, 1).unwrap();
    let mut bytes = Vec::new();
    let mut frames = Vec::new();
    for i in 0..=12 {
        input.now = i * 16;
        input.snowman = false;
        scene.advance(&input).unwrap();
        while let Some(packet) = scene.drain_behavior_packet() {
            bytes.extend(packet.body);
        }
        frames.push(scene.engine.simulation_digest().to_hex());
    }
    let render = |i: usize| {
        let bytes = crate::fluitty::behavior_frame(&bytes, i as u64 * 16_000_000, None).unwrap();
        let frame: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(frame["tick"], i.to_string());
        assert_eq!(frame["digest"], frames[i]);
        assert!(!frame["cells"].as_array().unwrap().is_empty());
        frame
    };
    let end = render(12);
    assert_ne!(render(3)["cells"], end["cells"]);
    assert_eq!(end, render(12));
    assert!(crate::fluitty::behavior_frame(&bytes, u64::MAX, None).is_none());
    // A valid CRC alone cannot authorize a fabricated continuation.
    use behavior_sidecar::{decode_sidecar_chunks, encode_sidecar_chunk, SidecarRecord};
    let mut records = decode_sidecar_chunks(&bytes).unwrap();
    let SidecarRecord::Progress {
        simulation_digest, ..
    } = &mut records.last_mut().unwrap().record
    else {
        panic!("missing progress")
    };
    *simulation_digest = Some("00".repeat(32));
    let bad = encode_sidecar_chunk(42, 1, &records).unwrap();
    assert!(crate::fluitty::behavior_frame(&bad, 192_000_000, None).is_none());
    records.remove(2);
    let gap = encode_sidecar_chunk(42, 1, &records).unwrap();
    assert!(crate::fluitty::behavior_frame(&gap, 48_000_000, None).is_none());
    *bytes.last_mut().unwrap() ^= 1;
    assert!(crate::fluitty::behavior_frame(&bytes, 0, None).is_none());
}

#[cfg(feature = "web")]
#[path = "behavior_archive_tests.rs"]
mod archive_tests;
