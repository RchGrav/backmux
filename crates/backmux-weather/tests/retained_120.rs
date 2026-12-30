use backmux_weather::{EffectControls, EnvironmentReport, SnowSeverity};
use fluitty_host_adapter::{HostEngineSession, RetainedCompositor};
use fluitty_scene_api::{OutputProgress, TerminalModeWant, ViewProfile};
use std::{sync::Arc, time::Instant};

#[test]
fn interactive_retained_frame_uses_one_commit_without_standalone_raster() {
    for (cols, rows) in [(200, 60), (252, 70)] {
        let profile = ViewProfile {
            cols,
            rows,
            configured_fps: Some(120.),
            ..Default::default()
        };
        let mut s = HostEngineSession::new(1, profile, Default::default()).unwrap();
        let mut graph =
            RetainedCompositor::with_scheduler(rows, cols, Arc::clone(s.world().scheduler()));
        s.apply_environment_report(&EnvironmentReport {
            snow_severity: SnowSeverity::Blizzard,
            precip_rate_scale: 1.,
            ambient_c: -1.5,
            ..Default::default()
        });
        let modes = TerminalModeWant::default();
        let mut timing = vec![];
        let mut painted = 0;
        let before = s.canvas_flush_count();
        let mut count = 0;
        for frame in 1..=264_u64 {
            let start = Instant::now();
            let ns = |f: u64| f * 1_000_000_000 / 120;
            let n = s.step_retained_ns(ns(frame) - ns(frame - 1));
            assert!(n > 0);
            count += n;
            s.commit_and_present_retained(&mut graph, frame, &modes)
                .unwrap();
            let out = s.output_mut();
            if let Some(batch_id) = out.pending_batch_id() {
                let bytes_written = out.pending_bytes().len();
                painted += usize::from(bytes_written > 0);
                out.on_output_progress(OutputProgress::WriteAccepted {
                    endpoint_id: 1,
                    epoch: 1,
                    batch_id,
                    bytes_written,
                    batch_complete: true,
                });
            }
            if frame > 24 {
                timing.push(start.elapsed().as_micros())
            }
        }
        assert_eq!(count, 528);
        assert_eq!(s.canvas_flush_count(), before);
        assert!(painted > 10);
        timing.sort_unstable();
        eprintln!("{cols}x{rows} simulated 120Hz, {} workers, {painted} nonempty batches, p50={}us p99={}us",s.world().scheduler().effective_workers(),timing[119],timing[237]);
    }
}
