use super::*;

#[test]
fn weather_fade_spends_only_elapsed_time() {
    let (mut scene, _) = fixture();
    let mut input = request();
    for ms in 0..=1600 {
        input.now = ms;
        scene.advance(&input).unwrap();
        let rate = scene.engine.environment_report().precip_rate_scale;
        if ms < 1600 {
            assert!(rate < 1.);
        } else {
            assert_eq!(rate, 1.);
        }
        assert!(scene.engine.world().sim_time_ns() <= ms as u64 * 1_000_000);
    }
}

#[test]
fn composed_ansi_restores_latest_edit_once_on_resize_with_original_colors() {
    use crate::fluitty::tests::{record_bytes, WIRE};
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
                    record_bytes,
                    std::ptr::null_mut(),
                    false,
                    std::ptr::null(),
                )
            },
            0
        );
        String::from_utf8(WIRE.take()).unwrap()
    };
    raw[255].flags = 4;
    raw[255].fg_idx = 42;
    raw[255].bg = [12, 34, 56];
    raw[255].ch = 'Q' as u32;
    assert!(emit(&mut sink, &raw, 12, 40, std::ptr::null()).contains('Q'));
    let mut q = request();
    let s = sink.scene.as_mut().unwrap();
    s.sync(12, 40, &raw, &[false; 480], marks, &[]).unwrap();
    s.advance(&q).unwrap();
    assert_eq!(s.due, Some(16));
    assert!(s.engine.all_active_leases().is_empty());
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
    assert!(out.contains("\x1b[2J"));
    assert!(!out.contains('Q'));
    assert!(out.contains(";38;5;42;48;2;12;34;56mZ"), "{out:?}");
    assert!(!emit(&mut sink, &raw, 15, 32, raw.as_ptr()).contains('Z'));

    q.clear = true;
    let h = std::ptr::from_mut(&mut sink).cast();
    let mask = [false; 480];
    // SAFETY: the UI thread owns the sink and both arrays for this call.
    assert!(unsafe { bm_scene_prepare(h, &q, 15, 32, raw.as_ptr(), mask.as_ptr(), marks) });
    assert!(!emit(&mut sink, &raw, 15, 32, raw.as_ptr()).contains("\x1b[2J"));
    assert_eq!(sink.grid.runs.len(), 15);
}
