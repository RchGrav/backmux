//! Regression tests verifying every performance, correctness, and VT/ANSI
//! defect from the external review of `backmux-engine.zip`.
use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter};
use backmux_engine::compositor::{
    Capability, Compositor, EffectConfig, EffectDeclaration, UserRestrictions,
};
use backmux_engine::effects::{DolphinEffect, Effect};
use backmux_engine::pixel_art::{LayerStack, PixelSurface};
use backmux_engine::snow_scene::SnowSceneEffect;
use backmux_engine::vt::{CellAttrs, CellBgState, GroundTruthCell, Rgb, TerminalSource, VtGrid, VtParser};

#[test]
fn perf_500k_px_end_to_end_damage_propagation() {
    // 1000x500 px == 500x125 cells == 62,500 cells.
    let (rows, cols) = (125, 500);
    let vt = VtGrid::new(rows, cols);
    let mut surf = PixelSurface::new(1000, 500);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let decl = EffectDeclaration::background_only();
    let cfg = EffectConfig::default();
    let rest = UserRestrictions::default();

    // Initial full frame.
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    assert_eq!(comp.telemetry.cells_evaluated, rows * cols);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);

    // 1. Nothing changed: 0 cells evaluated, 0 emitted.
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let (ansi, emitted) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert_eq!(comp.telemetry.cells_evaluated, 0, "idle frame must evaluate 0 cells");
    assert_eq!(emitted, 0);
    assert!(ansi.is_empty());

    // 2. One moving pixel (old cleared, new set): <= 32 cells evaluated, exactly 2 emitted.
    surf.damage.clear();
    surf.set(100, 100, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let (_, emitted_first) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert_eq!(emitted_first, 1);

    surf.damage.clear();
    surf.set(100, 100, Rgb::BLACK, 0);
    surf.set(500, 250, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let (_, emitted_move) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert!(
        comp.telemetry.cells_evaluated <= 32,
        "1 moving pixel evaluated {} cells (expected <= 32)",
        comp.telemetry.cells_evaluated
    );
    assert_eq!(emitted_move, 2);

    // Also confirm AnsiEmitter::emit slice diff emits exactly 0 on identical frame.
    let (_, emitted_same) = emitter.emit(comp.composed(), None);
    assert_eq!(emitted_same, 0);

    // 3. Full-screen unchanged background effect: 0 cells evaluated, 0 emitted.
    surf.damage.clear();
    surf.fill_bg_rect(0, 0, 1000, 500, Rgb::new(40, 55, 80), 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);

    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let (bg_ansi, bg_emit) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert_eq!(
        comp.telemetry.cells_evaluated, 0,
        "unchanged bg effect must evaluate 0 cells"
    );
    assert_eq!(bg_emit, 0);
    assert!(bg_ansi.is_empty());
}

#[test]
fn defect_1_transparent_occupied_glyph_never_erased() {
    let mut vt = VtGrid::new(2, 6);
    vt.set(
        0,
        0,
        GroundTruthCell {
            ch: 'X',
            fg: Rgb::WHITE,
            fg_is_default: false,
            bg: CellBgState::Transparent,
            attrs: CellAttrs(0),
            width: 1,
        },
    );
    let surf = PixelSurface::new(12, 8);
    let mut comp = Compositor::new(2, 6);
    let f = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert_eq!(f[0].ch, 'X', "transparent cell with no pixels must preserve 'X'");
    assert!(!f[0].effect_visible);
}

#[test]
fn defect_2_denied_foreground_adjustment_preserves_fg_strictly() {
    let orig_fg = Rgb::new(130, 130, 130);
    let mut vt = VtGrid::new(2, 8);
    vt.set(
        0,
        0,
        GroundTruthCell {
            ch: 'G',
            fg: orig_fg,
            fg_is_default: false,
            bg: CellBgState::TerminalDefault,
            attrs: CellAttrs(0),
            width: 1,
        },
    );
    let mut surf = PixelSurface::new(16, 8);
    surf.fill_bg_rect(0, 0, 16, 8, Rgb::new(128, 128, 128), 255);
    let restrictions = UserRestrictions {
        prohibit_foreground_adjustment: true,
        ..Default::default()
    };
    let mut comp = Compositor::new(2, 8);
    let f = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        restrictions,
        None,
        true,
    );
    assert_eq!(
        f[0].fg, orig_fg,
        "denied ForegroundAdjustment must never alter fg color"
    );
    assert!(
        f[0].bg.r < 128,
        "contrast mitigation should suppress bg instead of altering fg, got {:?}",
        f[0].bg
    );
    assert!(!comp.last_report.as_ref().unwrap().is_allowed(Capability::ForegroundAdjustment));
}

#[test]
fn defect_3_layer_stack_prevents_cross_effect_erasure() {
    let mut stack = LayerStack::new(16, 16);
    let l0 = stack.add_layer("base");
    let l1 = stack.add_layer("top");

    stack.layer_mut(l0).set(4, 4, Rgb::new(200, 100, 50), 255);
    stack.layer_mut(l1).set(4, 4, Rgb::new(50, 200, 255), 255);
    let c1 = stack.compose_dirty();
    assert_eq!(c1.get(4, 4), (Rgb::new(50, 200, 255), 255));

    // Clearing layer 1 reveals layer 0 intact.
    stack.layer_mut(l1).clear_all();
    let c2 = stack.compose_dirty();
    assert_eq!(c2.get(4, 4), (Rgb::new(200, 100, 50), 255));

    // Idle compose produces zero dirty tiles.
    let c3 = stack.compose_dirty();
    assert!(c3.damage.is_empty());
}

#[test]
fn defect_4_halfblock_adapter_maps_full_braille_surface_without_cropping() {
    let (rows, cols) = (10, 20);
    let vt = VtGrid::new(rows, cols);
    let mut surf = PixelSurface::new(cols * 2, rows * 4);
    // Paint pixel in the bottom-right corner of the Braille-sized surface.
    surf.set(cols * 2 - 2, rows * 4 - 2, Rgb::new(255, 180, 90), 255);
    let mut comp = Compositor::new(rows, cols);
    let f = comp.compose(
        &vt,
        &surf,
        &HalfBlockAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    let br = &f[(rows - 1) * cols + (cols - 1)];
    assert!(br.effect_visible, "bottom-right corner must remain visible under HalfBlockAdapter");
    assert_ne!(br.ch, ' ');
}

#[test]
fn defect_5_declaration_union_only_combines_active_effects() {
    let snow = SnowSceneEffect::new(80, 40, 1);
    let dolphin = DolphinEffect::new(80, 40);
    let combined = EffectDeclaration::union([snow.declaration(), dolphin.declaration()]);
    assert!(combined.can_background_animation);
    assert!(!combined.can_visual_text_disintegration);
    assert!(!combined.can_visual_text_displacement);
    assert!(!combined.can_terminal_content_mutation);
}

#[test]
fn vt_split_utf8_osc_wide_combining_and_ansi_attrs() {
    let mut vt = VtGrid::new(4, 24);
    let mut parser = VtParser::new();

    // Split '雪' ([0xE9, 0x9B, 0xAA]) across 1-byte feeds + combining accent + OSC title.
    parser.feed(&mut vt, b"\x1b]0;Secret Window Title\x07");
    for &b in "雪".as_bytes() {
        parser.feed(&mut vt, &[b]);
    }
    parser.feed(&mut vt, b"e\xcc\x81\x1b]2;Other\x1b\\Z");
    parser.feed(&mut vt, b"\x1bPignored DCS\x1b\\!");

    assert_eq!(vt.get(0, 0).unwrap().ch, '雪');
    assert_eq!(vt.get(0, 0).unwrap().width, 2);
    assert_eq!(vt.get(0, 1).unwrap().width, 0);
    assert_eq!(vt.get(0, 2).unwrap().ch, 'e');
    assert_eq!(vt.get(0, 3).unwrap().ch, 'Z');
    assert_eq!(vt.get(0, 4).unwrap().ch, '!');
    assert!(!vt.plain_text().contains("Title"));
    assert!(!vt.plain_text().contains("Other"));
    assert!(!vt.plain_text().contains("ignored"));

    // ANSI SGR attributes + wide cell continuation skipped cleanly.
    parser.feed(&mut vt, b"\x1b[2;1H\x1b[1;3;4;7mHi\x1b[0m");
    let surf = PixelSurface::new(48, 16);
    let mut comp = Compositor::new(4, 24);
    let f = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    let mut emitter = AnsiEmitter::new(4, 24);
    let (ansi, _) = emitter.emit(f, None);
    assert!(ansi.contains("\x1b[0;1;3;4;7m"), "expected combined SGR attrs in output");
    assert!(ansi.contains("雪e\u{301}Z!"), "wide char must not be overwritten by continuation");
}

struct MockExternalSource {
    rows: usize,
    cols: usize,
}

impl TerminalSource for MockExternalSource {
    fn source_id(&self) -> u64 { 99_999 }
    fn generation(&self) -> u64 { 1 }
    fn rows(&self) -> usize { self.rows }
    fn cols(&self) -> usize { self.cols }
    fn default_fg(&self) -> Rgb { Rgb::WHITE }
    fn default_bg(&self) -> Rgb { Rgb::new(10, 12, 16) }
    fn cell(&self, row: usize, col: usize) -> Option<GroundTruthCell> {
        if row == 0 && col == 0 {
            Some(GroundTruthCell {
                ch: 'P',
                fg: Rgb::WHITE,
                fg_is_default: false,
                bg: CellBgState::TerminalDefault,
                attrs: CellAttrs(0),
                width: 1,
            })
        } else {
            Some(GroundTruthCell::default())
        }
    }
}

#[test]
fn terminal_source_trait_bypasses_vt_parser() {
    let src = MockExternalSource { rows: 2, cols: 4 };
    let surf = PixelSurface::new(8, 8);
    let mut comp = Compositor::new(2, 4);
    let f = comp.compose_source(
        &src,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert_eq!(f[0].ch, 'P');
}

#[test]
fn snow_scene_stationary_snowman_emits_zero_false_damage() {
    let (rows, cols) = (24, 60);
    let vt = VtGrid::new(rows, cols);
    let mut surf = PixelSurface::new(cols * 2, rows * 4);
    let mut comp = Compositor::new(rows, cols);
    let mut ov = backmux_engine::compositor::VisualOverlay::default();
    let mut scene = SnowSceneEffect::new(cols * 2, (rows - 1) * 4, 2026);
    scene.prewarm_seconds(45.0);
    scene.spawn_demo_snowman(0.65);
    scene.clear_airborne_for_test();

    // First rasterize paints the settled snowbank + 3-tier snowman.
    scene.rasterize(&mut surf, &mut ov, &vt);
    let _ = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        scene.declaration(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        false,
    );
    assert!(surf.damage.pixels_changed > 0);

    // Second rasterize with identical stationary geometry must produce 0 changed px and 0 eval.
    surf.damage.clear();
    scene.rasterize(&mut surf, &mut ov, &vt);
    assert_eq!(
        surf.damage.pixels_changed, 0,
        "stationary snowman + snowbank must emit zero false pixel damage"
    );
    let _ = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        scene.declaration(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        false,
    );
    assert_eq!(
        comp.telemetry.cells_evaluated, 0,
        "stationary snowman + snowbank must evaluate 0 cells"
    );
    // Reserve bottom row untouched when scene_px_h == (rows - 1) * 4.
    for x in 0..surf.width() {
        for y in (rows - 1) * 4..surf.height() {
            assert_eq!(surf.get(x, y).1, 0, "HUD pixel row must remain empty");
        }
    }
}
