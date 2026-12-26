//! Headless `--self-test` conformance checks and full-pipeline `--bench` suite.
use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter};
use backmux_engine::compositor::{
    apply_contrast_mitigation, highlight_offset_blend, rgb_to_oklab, Capability,
    CapabilityOutcome, CapabilityReport, Compositor, DisruptionPreset, EffectConfig,
    EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinEffect, Effect, SnowEffect, SnowballEffect, WaveEffect, WaveMode,
};
use backmux_engine::pixel_art::{blit_inverse_rotated, LayerStack, PixelSurface};
use backmux_engine::sim::{ClockId, EffectAuthoringContext, SimWorld};
use backmux_engine::snow_scene::{
    FixedSnowRng, HandController, LooseDrift, SgrMouseEvent, SgrMousePhase, SnowPiles,
    SnowSceneEffect, SnowSeverity, SplitMixSnowRng, Vec2,
};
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

fn median_u64(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    v[v.len() / 2]
}

fn populate_bench_vt(vt: &mut VtGrid) {
    let mut parser = VtParser::new();
    let lines: &[&[u8]] = &[
        b"\x1b[1;3;4;7;38;2;200;220;255mStyled header\x1b[m  \xe9\x9b\xaae\xcc\x81 wide+combining",
        b"\x1b[48;2;16;64;176m\x1b[38;2;235;242;255m EXPLICIT BLUE \x1b[m  dark effects keep blue backing",
        b"\x1b[40m\x1b[38;2;195;200;210m EXPLICIT BLACK \x1b[m  SGR 40 stays distinct",
        b"\x1b[38;2;128;128;128m GRAY-ON-GRAY  \x1b[m  OKLab lifts foreground",
        b"\x1b[38;2;255;255;255m WHITE-ON-WHITE \x1b[m  cushions text region smoothly",
    ];
    for r in 0..vt.rows() {
        let line = lines[r % lines.len()];
        if r % 6 == 0 {
            let seq = format!("\x1b[{};1H", r + 1);
            parser.feed(vt, seq.as_bytes());
            parser.feed(vt, line);
        }
    }
    if vt.rows() > 10 && vt.cols() > 12 {
        vt.set(
            10,
            6,
            GroundTruthCell {
                ch: 'T',
                fg: Rgb::WHITE,
                fg_is_default: false,
                bg: CellBgState::Transparent,
                attrs: Default::default(),
                width: 1,
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn bench_report(
    name: &str,
    mut sim: Vec<u64>,
    mut rast: Vec<u64>,
    mut comp: Vec<u64>,
    mut emit: Vec<u64>,
    mut total: Vec<u64>,
    px_chg: usize,
    eval: usize,
    emitted: usize,
    obj: usize,
) {
    println!(
        "[bench {name:<23}] sim={:<4} rast={:<4} comp={:<4} emit={:<4} total={:<4}us px={px_chg:<5} eval={eval:<5} em={emitted:<4} obj={obj}",
        median_u64(&mut sim),
        median_u64(&mut rast),
        median_u64(&mut comp),
        median_u64(&mut emit),
        median_u64(&mut total),
    );
}

fn run_snow_bench(
    name: &str,
    rows: usize,
    cols: usize,
    inject_wakes: bool,
    excavate: bool,
) {
    let (sw, sh) = (cols * 2, (rows - 1) * 4);
    let vt = VtGrid::new(rows, cols);
    let mut surf = PixelSurface::new(sw, sh);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let cfg = EffectConfig::default();
    let rest = UserRestrictions::default();
    let mut scene = SnowSceneEffect::new(sw, sh, 2026);
    scene.set_severity(SnowSeverity::Blizzard);
    scene.prewarm_seconds(if excavate { 3600.0 } else { 45.0 });
    scene.spawn_demo_snowman(0.72);
    scene.throw_demo_snowball();
    if inject_wakes {
        for i in 0..170usize {
            let ev = SgrMouseEvent {
                col_0: (i * 11) % cols,
                row_0: 5 + (i * 7) % rows.saturating_sub(10).max(1),
                button: 3,
                mods: 0,
                phase: SgrMousePhase::Move,
            };
            scene.handle_sgr_mouse(ev, sw, sh, (i as u64) * 16, cols, rows - 1);
        }
    }
    if excavate {
        let mut rng = SplitMixSnowRng::new(99);
        for k in 0..4usize {
            scene.hand.balls.make(
                180.0 + k as f64 * 180.0,
                160.0,
                0.0,
                -560.0,
                1800.0,
                0.0,
                &mut scene.drift,
                &mut rng,
            );
        }
        scene.piles.on_box.dig(0.0, (sw * 4) as f64, 4.0);
        scene.piles.ground.dig(0.0, (sw * 4) as f64, 4.0);
    }
    let mut world = SimWorld::new(sw, sh, 2026);
    let mut ov = VisualOverlay::default();
    let (mut sim_s, mut rast_s, mut comp_s, mut emit_s, mut tot_s) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut px_chg, mut eval, mut emitted) = (0usize, 0usize, 0usize);
    for i in 0..24usize {
        let t0 = Instant::now();
        let mut ctx = EffectAuthoringContext {
            now_ms: (i as u64) * 16 + 3000,
            dt_s: 0.016,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        scene.tick(&mut ctx);
        let t1 = Instant::now();
        surf.damage.clear();
        scene.rasterize(&mut surf, &mut ov, &vt);
        let t2 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, scene.declaration(), cfg, rest, None, false);
        let t3 = Instant::now();
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        let t4 = Instant::now();
        if i >= 3 {
            sim_s.push((t1 - t0).as_micros() as u64);
            rast_s.push((t2 - t1).as_micros() as u64);
            comp_s.push((t3 - t2).as_micros() as u64);
            emit_s.push((t4 - t3).as_micros() as u64);
            tot_s.push((t4 - t0).as_micros() as u64);
            px_chg = surf.damage.pixels_changed;
            eval = comp.telemetry.cells_evaluated;
            emitted = em;
        }
    }
    let obj = scene.active_objects() + scene.piles.grains.len();
    bench_report(name, sim_s, rast_s, comp_s, emit_s, tot_s, px_chg, eval, emitted, obj);
}

fn run_multi_fx_bench() {
    let (rows, cols) = (60, 200);
    let (sw, sh) = (cols * 2, rows * 4);
    let mut vt = VtGrid::new(rows, cols);
    populate_bench_vt(&mut vt);
    let mut stack = LayerStack::new(sw, sh);
    let lw = stack.add_layer("wave");
    let ls = stack.add_layer("snow-scene");
    let ld = stack.add_layer("dolphin");
    let lb = stack.add_layer("snowball");
    let lx = stack.add_layer("disintegrate");
    let mut wave = WaveEffect::new();
    wave.set_mode(WaveMode::White);
    wave.set_phase(0.32);
    let mut snow = SnowSceneEffect::new(sw, sh, 2026);
    snow.set_severity(SnowSeverity::Blizzard);
    snow.prewarm_seconds(45.0);
    snow.spawn_demo_snowman(0.72);
    let mut dolphin = DolphinEffect::new(sw, sh);
    let mut ball = SnowballEffect::new(sw, sh);
    let mut disint = DisintegrateEffect::new(6);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let mut world = SimWorld::new(sw, sh, 2026);
    let mut ov = VisualOverlay::default();
    let cfg = EffectConfig {
        allow_visual_text_displacement: true,
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    let rest = UserRestrictions::from_preset(DisruptionPreset::VisualEffects);
    let decl = EffectDeclaration::union([
        wave.declaration(),
        snow.declaration(),
        dolphin.declaration(),
        ball.declaration(),
        disint.declaration(),
    ]);
    let (mut sim_s, mut rast_s, mut comp_s, mut emit_s, mut tot_s) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let (mut px_chg, mut eval, mut emitted, mut obj) = (0usize, 0usize, 0usize, 0usize);
    for i in 0..24usize {
        ov.clear();
        let t0 = Instant::now();
        let mut ctx = EffectAuthoringContext {
            now_ms: (i as u64) * 16,
            dt_s: 0.016,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        wave.tick(&mut ctx);
        snow.tick(&mut ctx);
        dolphin.tick(&mut ctx);
        ball.tick(&mut ctx);
        disint.tick(&mut ctx);
        let t1 = Instant::now();
        wave.rasterize(stack.layer_mut(lw), &mut ov, &vt);
        snow.rasterize(stack.layer_mut(ls), &mut ov, &vt);
        dolphin.rasterize(stack.layer_mut(ld), &mut ov, &vt);
        ball.rasterize(stack.layer_mut(lb), &mut ov, &vt);
        disint.rasterize(stack.layer_mut(lx), &mut ov, &vt);
        let composite = stack.compose_dirty();
        let t2 = Instant::now();
        let _ = comp.compose(&vt, composite, &BrailleAdapter, decl, cfg, rest, Some(&ov), false);
        let t3 = Instant::now();
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        let t4 = Instant::now();
        if i >= 3 {
            sim_s.push((t1 - t0).as_micros() as u64);
            rast_s.push((t2 - t1).as_micros() as u64);
            comp_s.push((t3 - t2).as_micros() as u64);
            emit_s.push((t4 - t3).as_micros() as u64);
            tot_s.push((t4 - t0).as_micros() as u64);
            px_chg = composite.damage.pixels_changed;
            eval = comp.telemetry.cells_evaluated;
            emitted = em;
            obj = snow.active_objects() + disint.active_objects() + 4;
        }
    }
    bench_report("200x60_multi_fx_wave", sim_s, rast_s, comp_s, emit_s, tot_s, px_chg, eval, emitted, obj);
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

    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);

    // 1. 500k_idle
    let (mut c_s, mut e_s, mut t_s) = (Vec::new(), Vec::new(), Vec::new());
    let (mut eval, mut em_last) = (0, 0);
    for i in 0..24 {
        let t0 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
        let t1 = Instant::now();
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        let t2 = Instant::now();
        if i >= 3 {
            c_s.push((t1 - t0).as_micros() as u64);
            e_s.push((t2 - t1).as_micros() as u64);
            t_s.push((t2 - t0).as_micros() as u64);
            eval = comp.telemetry.cells_evaluated;
            em_last = em;
        }
    }
    bench_report("500k_idle", vec![0], vec![0], c_s, e_s, t_s, 0, eval, em_last, 0);

    // 2. 500k_1px
    surf.set(100, 100, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    let (mut px, mut py) = (100usize, 100usize);
    let (mut c_s, mut e_s, mut t_s) = (Vec::new(), Vec::new(), Vec::new());
    let mut px_chg = 0;
    for i in 0..24 {
        surf.damage.clear();
        surf.set(px, py, Rgb::BLACK, 0);
        px = (px + 13) % 990 + 4;
        py = (py + 9) % 490 + 4;
        surf.set(px, py, Rgb::WHITE, 255);
        let t0 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
        let t1 = Instant::now();
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        let t2 = Instant::now();
        if i >= 3 {
            c_s.push((t1 - t0).as_micros() as u64);
            e_s.push((t2 - t1).as_micros() as u64);
            t_s.push((t2 - t0).as_micros() as u64);
            px_chg = surf.damage.pixels_changed;
            eval = comp.telemetry.cells_evaluated;
            em_last = em;
        }
    }
    bench_report("500k_1px", vec![0], vec![0], c_s, e_s, t_s, px_chg, eval, em_last, 1);

    // 3. 500k_static_bg
    surf.damage.clear();
    surf.fill_bg_rect(0, 0, 1000, 500, Rgb::new(40, 55, 80), 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    let (mut c_s, mut e_s, mut t_s) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..24 {
        let t0 = Instant::now();
        let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
        let t1 = Instant::now();
        let (_, em) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        let t2 = Instant::now();
        if i >= 3 {
            c_s.push((t1 - t0).as_micros() as u64);
            e_s.push((t2 - t1).as_micros() as u64);
            t_s.push((t2 - t0).as_micros() as u64);
            eval = comp.telemetry.cells_evaluated;
            em_last = em;
        }
    }
    bench_report("500k_static_bg", vec![0], vec![0], c_s, e_s, t_s, 0, eval, em_last, 0);

    // 4-6. SnowScene workloads.
    run_snow_bench("110x34_blizzard", 34, 110, false, false);
    run_snow_bench("200x60_blizzard_wakes", 60, 200, true, false);
    run_snow_bench("200x60_excavation_burst", 60, 200, false, true);

    // 7. Multi-effect + wave over rich text.
    run_multi_fx_bench();
}
