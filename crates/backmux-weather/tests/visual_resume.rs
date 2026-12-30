use backmux_weather::builtin_plan_by_name;
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_scene_api::{BoundaryCutPhase, Scene, SceneScope};

#[test]
fn immediate_and_next_frame_resume_with_live_text() {
    let glyphs: Vec<_> = (0..39)
        .map(|x| SourceGlyphSeed::from_char(1, 1, 6, x, 'A', [255; 3], true))
        .collect();
    for name in [
        "storm",
        "weather-memory",
        "environmental-world",
        "breeze",
        "orbital-loom",
        "burn",
        "melt",
        "decrypt",
        "crt",
        "destructible-sand",
        "dual-surface",
        "living-type",
        "dry-grains",
        "tidal-foundry",
    ] {
        let mut w = EngineWorld::new(Default::default());
        w.sync_source_glyphs(40, 12, &glyphs);
        w.install(
            builtin_plan_by_name(name).unwrap(),
            SceneScope::TerminalSurface(1),
        )
        .unwrap();
        for _ in 0..12 {
            w.step_ns(16_000_000);
        }
        let cp = w.capture_checkpoint(12, BoundaryCutPhase::PostBoundaryInput, vec![]);
        let mut restored = EngineWorld::new(Default::default());
        restored.sync_source_glyphs(40, 12, &glyphs);
        restored
            .restore_checkpoint(&cp)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        for ms in [192, 208] {
            if ms == 208 {
                w.step_ns(16_000_000);
                restored.step_ns(16_000_000);
            }
            let mut a = vec![];
            let mut b = vec![];
            w.collect_subpixel_samples(&mut a);
            restored.collect_subpixel_samples(&mut b);
            assert_eq!(a.len(), b.len(), "{name} {ms}ms");
            assert!(a == b, "{name} {ms}ms sample mismatch");
            let mut a = vec![];
            let mut b = vec![];
            w.collect_cell_bg_tints(&mut a);
            restored.collect_cell_bg_tints(&mut b);
            assert_eq!(a, b, "{name} {ms}ms tints");
            assert_eq!(
                w.simulation_digest(),
                restored.simulation_digest(),
                "{name} {ms}ms"
            );
        }
    }
}
