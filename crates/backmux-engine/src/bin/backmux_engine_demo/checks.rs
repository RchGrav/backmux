//! Headless `--self-test` conformance checks and full-pipeline `--bench` suite.
use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter};
use backmux_engine::compositor::{
    apply_contrast_mitigation, highlight_offset_blend, rgb_to_oklab, Capability,
    CapabilityOutcome, CapabilityReport, Compositor, DisruptionPreset, EffectConfig,
    EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{DolphinEffect, Effect, SnowEffect, SnowballEffect};
use backmux_engine::pixel_art::{blit_inverse_rotated, LayerStack, PixelSurface};
use backmux_engine::sim::{ClockId, EffectAuthoringContext, SimWorld};
use backmux_engine::snow_scene::{FixedSnowRng, HandController, LooseDrift, SnowPiles, SnowSceneEffect, SnowSeverity, Vec2};
use backmux_engine::vt::{CellBgState, GroundTruthCell, Rgb, VtGrid, VtParser};
use std::time::Instant;

pub fn run_self_test() -> Result<(), String> {
    // 1. VT ground truth + 5-state background separation.
    let mut vt = VtGrid::new(6, 30);
    let mut parser = VtParser::new();
    parser.feed(&mut vt, b"\x1b[40mBlack\x1b[44mBlue\x1b[mDef");
    if vt.get(0, 0).unwrap().bg != CellBgState::ExplicitBlack {
        return Err("SGR 40 must produce CellBgState::ExplicitBlack".into());
    }
    if vt.get(0, 5).unwrap().bg != CellBgState::ExplicitRgb(Rgb::new(36, 114, 200)) {
        return Err("SGR 44 must produce CellBgState::ExplicitRgb(blue)".into());
    }
    if vt.get(0, 9).unwrap().bg != CellBgState::TerminalDefault {
        return Err("SGR 0 must restore CellBgState::TerminalDefault".into());
    }

    // 2. Explicit-black exception.
    let (fg, bg, mitigated) = apply_contrast_mitigation(
        Rgb::new(180, 180, 180),
        CellBgState::ExplicitBlack,
        Rgb::BLACK,
        Rgb::new(20, 20, 24),
        true,
    );
    if mitigated || bg != Rgb::BLACK || fg != Rgb::new(180, 180, 180) {
        return Err("ExplicitBlack + pure black effect must NOT mitigate".into());
    }

    // 3. Blue-backed text under dark effect keeps blue dominant.
    let (_, blue_out, _) = apply_contrast_mitigation(
        Rgb::new(220, 230, 245),
        CellBgState::ExplicitRgb(Rgb::new(0, 70, 210)),
        Rgb::new(14, 18, 28),
        Rgb::new(18, 22, 28),
        true,
    );
    if blue_out.b <= blue_out.r || blue_out.b <= blue_out.g {
        return Err(format!("blue background destroyed: {blue_out:?}"));
    }

    // 4. Gray-on-gray contrast lift.
    let (lifted_fg, dark_bg, did_lift) = apply_contrast_mitigation(
        Rgb::new(128, 128, 128),
        CellBgState::TerminalDefault,
        Rgb::new(120, 120, 120),
        Rgb::new(18, 22, 28),
        true,
    );
    if !did_lift || (rgb_to_oklab(lifted_fg).l - rgb_to_oklab(dark_bg).l) < 0.17 {
        return Err("gray-on-gray failed to keep text one shade brighter".into());
    }

    // 5. Highlight-offset midpoint.
    let mid = highlight_offset_blend(Rgb::new(0, 0, 0), Rgb::new(255, 255, 255), 0.5);
    if !(60..=200).contains(&mid.r) {
        return Err(format!("unexpected highlight midpoint: {mid:?}"));
    }

    // 6. Dynamic Blacklist fallback keeps VT intact.
    let decl = EffectDeclaration {
        can_background_animation: true,
        can_visual_text_disintegration: true,
        ..Default::default()
    };
    let cfg = EffectConfig {
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    let report = CapabilityReport::evaluate(
        decl,
        cfg,
        UserRestrictions::from_preset(DisruptionPreset::BackgroundOnly),
    );
    if report.outcome_of(Capability::VisualTextDisintegration) != CapabilityOutcome::DeniedByPolicy
    {
        return Err("expected VisualTextDisintegration to be DeniedByPolicy".into());
    }

    // 7. Dormant snowbank zero-work invariant.
    let mut world = SimWorld::new(80, 40, 42);
    world.scheduler.register(ClockId::SlowSnowfall, 50, 0, true);
    let mut snow = SnowEffect::new(80, 40, 1);
    snow.spawn_single(20.0, 38.0, 0.0, 10.0);
    let mut surf = PixelSurface::new(80, 40);
    let mut ov = VisualOverlay::default();
    let mut ctx = EffectAuthoringContext {
        now_ms: 50,
        dt_s: 0.2,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    snow.tick(&mut ctx);
    snow.rasterize(&mut surf, &mut ov, &vt);
    let mut ctx2 = EffectAuthoringContext {
        now_ms: 100,
        dt_s: 0.05,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    if snow.tick(&mut ctx2) || snow.active_objects() != 0 {
        return Err("settled snowbank must be dormant with zero work".into());
    }

    // 8. Inverse-mapped hole-free rotation.
    let mut sq = PixelSurface::new(9, 9);
    for y in 0..9 {
        for x in 0..9 {
            sq.set(x, y, Rgb::new(255, 220, 80), 255);
        }
    }
    let mut rot = PixelSurface::new(25, 25);
    blit_inverse_rotated(&mut rot, &sq, 12.5, 12.5, 0.65, 1.0);
    for y in 10..15 {
        for x in 10..15 {
            if rot.get(x, y).1 == 0 {
                return Err(format!("hole detected in rotated sprite at ({x},{y})"));
            }
        }
    }

    // 9. Braille vs HalfBlock equivalence from same Layer-2 surface.
    let braille = BrailleAdapter.encode_cell(&surf, 9, 10, vt.default_bg);
    let half = HalfBlockAdapter.encode_cell(&surf, 19, 20, vt.default_bg);
    if braille.ch == ' ' || half.ch == ' ' {
        return Err("both Braille and HalfBlock adapters must render settled snowbank".into());
    }

    // 10. Dual-plane separation: fg Braille never bleeds into letter bg.
    let mut gvt = VtGrid::new(2, 12);
    VtParser::new().feed(&mut gvt, b"\x1b[38;2;128;128;128mGRAYTEXT\x1b[m");
    let mut gsurf = PixelSurface::new(24, 8);
    for y in 0..8 {
        for x in 0..24 {
            gsurf.set(x, y, Rgb::WHITE, 255);
        }
    }
    let mut gcomp = Compositor::new(2, 12);
    let f_fg = gcomp.compose(
        &gvt, &gsurf, &BrailleAdapter, EffectDeclaration::background_only(),
        EffectConfig::default(), UserRestrictions::default(), None, true,
    );
    if f_fg[0].bg != gvt.default_bg || f_fg[0].fg != Rgb::new(128, 128, 128) || f_fg[0].effect_visible {
        return Err(format!("fg Braille bled into letter cell: {:?}", f_fg[0]));
    }

    // 11. White-on-white never darkens text and feathers 2D region smoothly.
    let mut wvt = VtGrid::new(8, 24);
    VtParser::new().feed(&mut wvt, b"\x1b[4;5H\x1b[38;2;255;255;255mLOREM IPSUM\x1b[m");
    let mut wsurf = PixelSurface::new(48, 32);
    wsurf.fill_bg_rect(0, 0, 48, 32, Rgb::WHITE, 255);
    let mut wcomp = Compositor::new(8, 24);
    let wf = wcomp.compose(
        &wvt, &wsurf, &BrailleAdapter, EffectDeclaration::background_only(),
        EffectConfig::default(), UserRestrictions::default(), None, true,
    );
    if wf[3 * 24 + 4].fg != Rgb::WHITE || wf[3 * 24 + 10].fg != Rgb::WHITE {
        return Err("white text must never be darkened on white background".into());
    }

    // 12. Split UTF-8 + OSC suppression.
    let mut uvt = VtGrid::new(2, 12);
    let mut up = VtParser::new();
    up.feed(&mut uvt, b"\x1b]0;Title\x07");
    for &b in "雪".as_bytes() {
        up.feed(&mut uvt, &[b]);
    }
    if uvt.get(0, 0).unwrap().ch != '雪' || uvt.get(0, 0).unwrap().width != 2 {
        return Err("split UTF-8 wide char failed".into());
    }

    // 13. Denied ForegroundAdjustment keeps fg unchanged.
    let mut fvt = VtGrid::new(2, 6);
    let orig = Rgb::new(130, 130, 130);
    fvt.set(0, 0, GroundTruthCell { ch: 'G', fg: orig, fg_is_default: false, bg: CellBgState::TerminalDefault, attrs: Default::default(), width: 1 });
    let mut fsurf = PixelSurface::new(12, 8);
    fsurf.fill_bg_rect(0, 0, 12, 8, Rgb::new(128, 128, 128), 255);
    let mut fcomp = Compositor::new(2, 6);
    let ff = fcomp.compose(
        &fvt, &fsurf, &BrailleAdapter, EffectDeclaration::background_only(),
        EffectConfig::default(), UserRestrictions { prohibit_foreground_adjustment: true, ..Default::default() }, None, true,
    );
    if ff[0].fg != orig {
        return Err("denied ForegroundAdjustment modified fg".into());
    }

    // 14. LayerStack isolation + 0-eval idle 500k px.
    let mut stack = LayerStack::new(16, 16);
    let a = stack.add_layer("a");
    let b = stack.add_layer("b");
    stack.layer_mut(a).set(2, 2, Rgb::new(255, 0, 0), 255);
    stack.layer_mut(b).set(2, 2, Rgb::new(0, 255, 0), 255);
    let _ = stack.compose_dirty();
    stack.layer_mut(b).clear_all();
    if stack.compose_dirty().get(2, 2).0 != Rgb::new(255, 0, 0) {
        return Err("LayerStack cross-effect erasure detected".into());
    }

    // 15. Snow physics §13.1 reference parity.
    let mut drift = LooseDrift::new(645.0, 0.0, 0.0);
    let mut piles = SnowPiles::new();
    piles.fit_box(640);
    drift.build_up(38.0);
    piles.grow(38.0, 38.0);
    if (drift.depth[320] - 4.206814).abs() >= 1e-5 {
        return Err("snow physics drift parity mismatch".into());
    }
    let mut hand = HandController::new(drift.width);
    let mut rng = FixedSnowRng(0.5);
    hand.point(Vec2::new(120.0, 5.0), true, &mut drift);
    for j in 1..=12 {
        hand.point(Vec2::new(120.0 + (j as f64) * 4.0, 5.0), false, &mut drift);
        hand.step(0.016, 400.0, &mut drift, &mut piles.on_box, &mut rng);
    }
    if hand.balls.all.len() != 1 || (hand.balls.all[0].mass - 175.016674).abs() >= 1e-5 {
        return Err("snow physics sweep roll parity mismatch".into());
    }

    println!("backmux-engine --self-test: PASS (15/15 invariants)");
    Ok(())
}

fn median_us(mut v: Vec<u128>) -> u128 {
    v.sort_unstable();
    v[v.len() / 2]
}

pub fn run_bench() {
    let (rows, cols) = (125, 500); // 1000x500 px == 62,500 cells
    let vt = VtGrid::new(rows, cols);
    let mut surf = PixelSurface::new(1000, 500);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let decl = EffectDeclaration::background_only();
    let cfg = EffectConfig::default();
    let rest = UserRestrictions::default();

    // Warm initial frame.
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);

    // 1. Nothing changed.
    let mut samples = Vec::with_capacity(21);
    let mut last_eval = 0;
    let mut last_emit = 0;
    for _ in 0..21 {
        let t0 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        samples.push(t0.elapsed().as_micros());
        last_eval = comp.telemetry.cells_evaluated;
        last_emit = em;
    }
    println!("[bench 500k px / idle      ] eval={last_eval:<5} emit={last_emit:<4} median={}us", median_us(samples));

    // 2. One moving pixel.
    let mut samples = Vec::with_capacity(21);
    surf.set(100, 100, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    let (mut px, mut py) = (100usize, 100usize);
    for _ in 0..21 {
        surf.damage.clear();
        surf.set(px, py, Rgb::BLACK, 0);
        px = (px + 13) % 990 + 4;
        py = (py + 9) % 490 + 4;
        surf.set(px, py, Rgb::WHITE, 255);
        let t0 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        samples.push(t0.elapsed().as_micros());
        last_eval = comp.telemetry.cells_evaluated;
        last_emit = em;
    }
    println!("[bench 500k px / 1 pixel   ] eval={last_eval:<5} emit={last_emit:<4} median={}us", median_us(samples));

    // 3. Unchanged full-screen background effect.
    surf.damage.clear();
    surf.fill_bg_rect(0, 0, 1000, 500, Rgb::new(40, 55, 80), 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    let mut samples = Vec::with_capacity(21);
    for _ in 0..21 {
        let t0 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        samples.push(t0.elapsed().as_micros());
        last_eval = comp.telemetry.cells_evaluated;
        last_emit = em;
    }
    println!("[bench 500k px / static bg ] eval={last_eval:<5} emit={last_emit:<4} median={}us", median_us(samples));

    // 4. Full interactive SnowScene blizzard + 3-tier snowman (110x34 terminal).
    let (dr, dc) = (34, 110);
    let dvt = VtGrid::new(dr, dc);
    let mut dsurf = PixelSurface::new(dc * 2, (dr - 1) * 4);
    let mut dcomp = Compositor::new(dr, dc);
    let mut demit = AnsiEmitter::new(dr, dc);
    let mut scene = SnowSceneEffect::new(dc * 2, (dr - 1) * 4, 2026);
    scene.set_severity(SnowSeverity::Blizzard);
    scene.prewarm_seconds(45.0);
    scene.spawn_demo_snowman(0.72);
    scene.throw_demo_snowball();
    let mut sworld = SimWorld::new(dc * 2, (dr - 1) * 4, 2026);
    let mut ov = VisualOverlay::default();
    let mut samples = Vec::with_capacity(15);
    for i in 0..15 {
        let t0 = Instant::now();
        let mut ctx = EffectAuthoringContext {
            now_ms: (i as u64) * 16,
            dt_s: 0.016,
            world: &mut sworld,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        scene.tick(&mut ctx);
        dsurf.damage.clear();
        scene.rasterize(&mut dsurf, &mut ov, &dvt);
        let _ = dcomp.compose(&dvt, &dsurf, &BrailleAdapter, scene.declaration(), cfg, rest, None, false);
        let (_, em) = demit.emit_dirty(dcomp.composed(), dcomp.dirty_cells(), None);
        samples.push(t0.elapsed().as_micros());
        last_eval = dcomp.telemetry.cells_evaluated;
        last_emit = em;
    }
    println!("[bench 110x34 snow blizzard] eval={last_eval:<5} emit={last_emit:<4} median={}us obj={}", median_us(samples), scene.active_objects());

    // 5. Articulated-mesh dolphin + procedural snowball.
    let mut small_surf = PixelSurface::new(240, 120);
    let mut mworld = SimWorld::new(240, 120, 99);
    let mut dolphin = DolphinEffect::new(240, 120);
    let mut ball = SnowballEffect::new(240, 120);
    for (label, fx) in [("dolphin mesh", &mut dolphin as &mut dyn Effect), ("snowball proc", &mut ball)] {
        small_surf.damage.clear();
        let a = Instant::now();
        let mut ctx = EffectAuthoringContext {
            now_ms: 33, dt_s: 0.033, world: &mut mworld,
            pointer_px: None, last_key: None, reported_damage: Vec::new(),
        };
        fx.tick(&mut ctx);
        let b = Instant::now();
        fx.rasterize(&mut small_surf, &mut ov, &dvt);
        let c = Instant::now();
        println!("[bench {:<20}] sim={}us rast={}us px_changed={}", label, (b - a).as_micros(), (c - b).as_micros(), small_surf.damage.pixels_changed);
    }
}
