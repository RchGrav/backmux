//! Particle lifecycle, sub-tile precision, shared compositor service
//! preservation, and 40-frame multi-effect incremental-vs-full equivalence tests.
use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter};
use backmux_engine::compositor::{
    apply_contrast_mitigation, highlight_offset_blend, rgb_to_oklab, Capability,
    CapabilityOutcome, CapabilityReport, Compositor, DisruptionPreset, EffectConfig,
    EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinEffect, Effect, SnowEffect, SnowballEffect, WaveEffect, WaveMode,
};
use backmux_engine::pixel_art::{LayerStack, PixelSurface};
use backmux_engine::sim::{ClockId, EffectAuthoringContext, SimWorld};
use backmux_engine::snow_scene::{
    SgrMouseEvent, SgrMousePhase, SnowPiles, SnowSceneEffect, SnowSeverity, SplitMixSnowRng,
};
use backmux_engine::vt::{CellAttrs, CellBgState, GroundTruthCell, Rgb, VtGrid, VtParser};

#[test]
fn subtile_500k_1px_evaluates_exact_two_cells() {
    let (rows, cols) = (125, 500); // 1000x500 px == 62,500 cells
    let vt = VtGrid::new(rows, cols);
    let mut surf = PixelSurface::new(1000, 500);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let decl = EffectDeclaration::background_only();
    let cfg = EffectConfig::default();
    let rest = UserRestrictions::default();

    surf.set(100, 100, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let _ = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);

    surf.damage.clear();
    surf.set(100, 100, Rgb::BLACK, 0);
    surf.set(501, 251, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let (_, emitted) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert_eq!(
        comp.telemetry.cells_evaluated, 2,
        "moving 1 px to a different 2x4 cell must evaluate exactly 2 cells"
    );
    assert_eq!(emitted, 2);

    // Moving 1 px within the same 2x4 cell evaluates exactly 1 cell and emits 1 cell.
    surf.damage.clear();
    surf.set(501, 251, Rgb::BLACK, 0);
    surf.set(500, 250, Rgb::WHITE, 255);
    let _ = comp.compose(&vt, &surf, &BrailleAdapter, decl, cfg, rest, None, false);
    let (_, emitted_same) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert_eq!(comp.telemetry.cells_evaluated, 1);
    assert_eq!(emitted_same, 1);
}

#[test]
fn particle_lifecycles_crumbs_grains_wakes_and_cessation() {
    let (sw, sh) = (160, 80);
    let mut scene = SnowSceneEffect::new(sw, sh, 77);
    scene.set_severity(SnowSeverity::Heavy);
    scene.prewarm_seconds(620.0); // activates delayed ground pile
    let mut world = SimWorld::new(sw, sh, 77);

    // Inject pointer wakes and verify flakes respond without NaN/panic.
    for i in 0..20usize {
        let ev = SgrMouseEvent {
            col_0: 5 + i * 3,
            row_0: 8,
            button: 3,
            mods: 0,
            phase: SgrMousePhase::Move,
        };
        scene.handle_sgr_mouse(ev, sw, sh, (i as u64) * 16, 80, 20);
    }

    // Trigger 13th-ball eviction -> bursts oldest into crumbs.
    let mut rng = SplitMixSnowRng::new(123);
    for k in 0..13 {
        scene.hand.balls.make(
            80.0 + k as f64 * 30.0,
            120.0,
            0.0,
            0.0,
            400.0,
            0.0,
            &mut scene.drift,
            &mut rng,
        );
    }
    assert!(!scene.drift.crumbs.is_empty(), "13th ball burst should emit crumbs");

    // Trigger cave-in -> emits excavation grains.
    scene.piles.on_box.dig(0.0, (sw * 4) as f64, 4.0);
    scene.piles.ground.dig(0.0, (sw * 4) as f64, 4.0);
    let mut ctx = EffectAuthoringContext {
        now_ms: 400,
        dt_s: 0.016,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    scene.tick(&mut ctx);
    assert!(!scene.piles.grains.is_empty(), "cave-in should emit excavation grains");

    // Let cave-in settle, then cease snowfall and verify pile remains intact while flakes drain.
    scene.apply_report(None, 0.0);
    for step in 1..=120u64 {
        let mut c = EffectAuthoringContext {
            now_ms: 400 + step * 16,
            dt_s: 0.016,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        scene.tick(&mut c);
    }
    let saved_pile = scene.piles.on_box.depth.clone();
    for step in 121..=1600u64 {
        let mut c = EffectAuthoringContext {
            now_ms: 400 + step * 16,
            dt_s: 0.016,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        scene.tick(&mut c);
    }
    assert_eq!(scene.airborne_flakes(), 0);
    assert!(scene.drift.crumbs.is_empty(), "all crumbs must land/expire");
    assert!(scene.piles.grains.is_empty(), "all excavation grains must expire");
    assert_eq!(scene.piles.on_box.depth, saved_pile, "snowfall end keeps pile intact");

    // Standalone SnowEffect dormancy invariant.
    let mut snow = SnowEffect::new(40, 20, 4);
    snow.spawn_single(10.0, 18.0, 0.0, 20.0);
    let mut s_ctx = EffectAuthoringContext {
        now_ms: 16,
        dt_s: 0.25,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    snow.tick(&mut s_ctx);
    let mut surf = PixelSurface::new(40, 20);
    snow.rasterize(&mut surf, &mut VisualOverlay::default(), &VtGrid::new(5, 20));
    assert!(snow.is_dormant());
    let mut s_ctx2 = EffectAuthoringContext {
        now_ms: 50,
        dt_s: 0.05,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    s_ctx2.world.scheduler.register(ClockId::SlowSnowfall, 50, 0, true);
    assert!(!snow.tick(&mut s_ctx2));
    assert_eq!(snow.active_objects(), 0);
}

#[test]
fn compositor_services_and_five_bg_states_preserved() {
    // 1. OKLab contrast rules: gray lift, white-on-white suppression, explicit-black, blue hue, offset blend.
    let (lifted_fg, suppressed_bg, did) = apply_contrast_mitigation(
        Rgb::new(128, 128, 128),
        CellBgState::TerminalDefault,
        Rgb::new(122, 122, 122),
        Rgb::new(18, 22, 28),
        true,
    );
    assert!(did);
    assert!(rgb_to_oklab(lifted_fg).l > rgb_to_oklab(Rgb::new(128, 128, 128)).l);
    assert!(rgb_to_oklab(lifted_fg).l - rgb_to_oklab(suppressed_bg).l >= 0.17);

    let (eb_fg, eb_bg, eb_did) = apply_contrast_mitigation(
        Rgb::new(150, 150, 150),
        CellBgState::ExplicitBlack,
        Rgb::BLACK,
        Rgb::new(20, 20, 24),
        true,
    );
    assert!(!eb_did);
    assert_eq!((eb_fg, eb_bg), (Rgb::new(150, 150, 150), Rgb::BLACK));

    let blue = Rgb::new(16, 64, 190);
    let (_, blue_out, _) = apply_contrast_mitigation(
        Rgb::new(235, 242, 255),
        CellBgState::ExplicitRgb(blue),
        Rgb::new(10, 12, 18),
        Rgb::new(18, 22, 28),
        true,
    );
    assert!(blue_out.b > blue_out.r && blue_out.b > blue_out.g);
    let mid = highlight_offset_blend(Rgb::BLACK, Rgb::WHITE, 0.5);
    assert!((60..=200).contains(&mid.r));

    // 2. Feathered 2D suppression + word-gap bridging + prohibited fg adjustment + all 5 bg states.
    let mut vt = VtGrid::new(6, 26);
    VtParser::new().feed(&mut vt, b"\x1b[3;5H\x1b[38;2;255;255;255mHI  ME\x1b[m");
    vt.set(0, 0, GroundTruthCell { ch: 'X', fg: Rgb::WHITE, bg: CellBgState::Transparent, ..Default::default() });
    vt.set(0, 1, GroundTruthCell { ch: ' ', fg: Rgb::WHITE, bg: CellBgState::Transparent, ..Default::default() });
    vt.set(0, 2, GroundTruthCell { ch: 'U', fg: Rgb::new(128, 128, 128), bg: CellBgState::Unknown, ..Default::default() });
    vt.set(0, 3, GroundTruthCell { ch: 'B', fg: Rgb::WHITE, bg: CellBgState::ExplicitBlack, ..Default::default() });
    vt.set(0, 4, GroundTruthCell { ch: 'R', fg: Rgb::WHITE, bg: CellBgState::ExplicitRgb(blue), ..Default::default() });

    let mut stack = LayerStack::new(52, 24);
    let l_bg = stack.add_layer("bg");
    let l_fg = stack.add_layer("fg");
    stack.layer_mut(l_bg).fill_bg_rect(0, 0, 52, 24, Rgb::WHITE, 255);
    // Foreground Braille dot on top of letter cell must remain occluded behind text.
    stack.layer_mut(l_fg).set(8, 8, Rgb::new(255, 0, 0), 255);
    let composite = stack.compose_dirty();

    let mut comp = Compositor::new(6, 26);
    let frame = comp.compose(
        &vt,
        composite,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert_eq!(frame[0].ch, 'X');
    assert!(frame[0].effect_visible);
    assert_eq!(frame[1].ch, ' ');
    assert!(frame[1].effect_visible);
    assert_eq!(frame[2].ch, 'U');
    assert!(rgb_to_oklab(frame[2].fg).l > rgb_to_oklab(Rgb::new(128, 128, 128)).l);
    assert_eq!(frame[3].ch, 'B');
    assert!(frame[4].bg.b > frame[4].bg.r);
    // Word gap (col 6, 7) bridged and white letters never darkened.
    let gap_r = frame[2 * 26 + 6].bg.r;
    assert!(gap_r < 220 && frame[2 * 26 + 4].fg == Rgb::WHITE && frame[2 * 26 + 9].fg == Rgb::WHITE);
    // Feathered halo spans ±2 rows and ±4 cols without jumping to 255 immediately.
    assert!(frame[26 + 6].bg.r > gap_r && frame[26 + 6].bg.r < 255);
    assert!(frame[2 * 26 + 2].bg.r > gap_r && frame[2 * 26 + 2].bg.r < 255);
    let prev_u_bg_r = frame[2].bg.r;

    // Prohibit foreground adjustment: 'U' keeps exact original fg while bg suppresses further.
    let f_locked = comp.compose(
        &vt,
        composite,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions { prohibit_foreground_adjustment: true, ..Default::default() },
        None,
        true,
    );
    assert_eq!(f_locked[2].fg, Rgb::new(128, 128, 128));
    assert!(f_locked[2].bg.r < prev_u_bg_r);

    // Foreground-only Braille pixels never leak into letter cell bg.
    let mut fg_only = PixelSurface::new(52, 24);
    fg_only.set(8, 8, Rgb::new(255, 0, 0), 255);
    let f_fg = comp.compose(
        &vt,
        &fg_only,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert_eq!(f_fg[2 * 26 + 4].ch, 'H');
    assert_eq!(f_fg[2 * 26 + 4].bg, vt.default_bg);
    assert!(!f_fg[2 * 26 + 4].effect_visible);
}

#[test]
fn wide_combining_attrs_displacement_and_capability_outcomes() {
    let mut vt = VtGrid::new(3, 14);
    VtParser::new().feed(&mut vt, b"\x1b[1;2;3;4;7m\xe9\x9b\xaae\xcc\x81OK\x1b[0m");
    let before = vt.plain_text();
    let mut comp = Compositor::new(3, 14);
    let surf = PixelSurface::new(28, 12);
    let mut ov = VisualOverlay::default();
    ov.row_shift.push((0, 2));
    let mut decl = EffectDeclaration::background_only();
    decl.can_visual_text_displacement = true;
    let cfg = EffectConfig {
        allow_visual_text_displacement: true,
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    // VisualEffects allows displacement and keeps combining/attrs intact.
    let f = comp.compose(
        &vt, &surf, &BrailleAdapter, decl, cfg,
        UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
        Some(&ov), false,
    );
    assert_eq!(f[0].ch, ' ');
    assert_eq!(f[1].ch, ' ');
    assert_eq!(f[2].ch, '雪');
    assert_eq!(f[2].width, 2);
    assert_eq!(f[3].width, 0);
    assert_eq!(f[4].ch, 'e');
    assert_eq!(f[4].combining.as_deref(), Some("\u{0301}"));
    assert!(f[4].attrs.has(CellAttrs::BOLD));
    assert!(f[4].attrs.has(CellAttrs::DIM));
    assert!(f[4].attrs.has(CellAttrs::ITALIC));
    assert!(f[4].attrs.has(CellAttrs::UNDERLINE));
    assert!(f[4].attrs.has(CellAttrs::REVERSE));
    let (ansi, _) = AnsiEmitter::new(3, 14).emit_dirty(comp.composed(), comp.dirty_cells(), None);
    assert!(ansi.contains("雪e\u{0301}OK"));
    assert_eq!(vt.plain_text(), before);

    // Clipping at right edge and i32::MIN.
    ov.row_shift = vec![(0, 13)];
    let clipped = comp.compose(
        &vt, &surf, &BrailleAdapter, decl, cfg,
        UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
        Some(&ov), false,
    );
    assert_eq!(clipped[13].ch, ' ');
    ov.row_shift = vec![(0, i32::MIN)];
    let min_shift = comp.compose(
        &vt, &surf, &BrailleAdapter, decl, cfg,
        UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
        Some(&ov), false,
    );
    assert!(min_shift[..14].iter().all(|c| c.ch == ' '));

    // All 4 CapabilityOutcome variants + warning generation.
    let report = CapabilityReport::evaluate(
        decl,
        EffectConfig {
            allow_visual_text_displacement: true,
            allow_visual_text_disintegration: false,
            ..Default::default()
        },
        UserRestrictions::from_preset(DisruptionPreset::BackgroundOnly),
    );
    assert_eq!(report.outcome_of(Capability::BackgroundAnimation), CapabilityOutcome::Allowed);
    assert_eq!(report.outcome_of(Capability::VisualTextDisplacement), CapabilityOutcome::DeniedByPolicy);
    assert_eq!(report.outcome_of(Capability::VisualTextDisintegration), CapabilityOutcome::NotDeclared);
    assert_eq!(report.outcome_of(Capability::TerminalContentMutation), CapabilityOutcome::NotDeclared);
    assert!(!report.warnings.is_empty());

    let mut d2 = decl;
    d2.can_visual_text_disintegration = true;
    let r2 = CapabilityReport::evaluate(
        d2,
        EffectConfig { allow_visual_text_disintegration: false, ..Default::default() },
        UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
    );
    assert_eq!(r2.outcome_of(Capability::VisualTextDisintegration), CapabilityOutcome::DisabledByConfig);
}

#[test]
fn forty_frame_multi_effect_incremental_equals_full_bit_exact() {
    let (rows, cols) = (24, 60);
    let (sw, sh) = (cols * 2, rows * 4);
    let mut vt = VtGrid::new(rows, cols);
    let mut parser = VtParser::new();
    parser.feed(&mut vt, b"\x1b[2;3H\x1b[38;2;255;255;255mWHITE TEXT\x1b[m");
    parser.feed(&mut vt, b"\x1b[5;3H\x1b[38;2;128;128;128mGRAY  WAVE\x1b[m");
    parser.feed(&mut vt, b"\x1b[7;3H\x1b[48;2;16;64;176mBLUE\x1b[m \x1b[40mBLK\x1b[m \xe9\x9b\xaae\xcc\x81");
    parser.feed(&mut vt, b"\x1b[10;3H\x1b[1;3;4mDISINTEGRATE ME\x1b[m");

    let mut stack = LayerStack::new(sw, sh);
    let lw = stack.add_layer("wave");
    let ls = stack.add_layer("snow");
    let ld = stack.add_layer("dolphin");
    let lb = stack.add_layer("ball");
    let lx = stack.add_layer("disint");

    let mut wave = WaveEffect::new();
    wave.set_phase(0.2);
    let mut snow = SnowSceneEffect::new(sw, sh, 2026);
    snow.set_severity(SnowSeverity::Heavy);
    snow.prewarm_seconds(610.0);
    snow.spawn_demo_snowman(0.68);
    snow.throw_demo_snowball();
    let mut dolphin = DolphinEffect::new(sw, sh);
    let mut ball = SnowballEffect::new(sw, sh);
    let mut disint = DisintegrateEffect::new(9);

    let mut world = SimWorld::new(sw, sh, 2026);
    let mut ov = VisualOverlay::default();
    let mut comp_inc = Compositor::new(rows, cols);
    let mut comp_full = Compositor::new(rows, cols);
    let decl = EffectDeclaration::union([
        wave.declaration(),
        snow.declaration(),
        dolphin.declaration(),
        ball.declaration(),
        disint.declaration(),
    ]);
    let cfg = EffectConfig {
        allow_visual_text_displacement: true,
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    let rest = UserRestrictions::from_preset(DisruptionPreset::VisualEffects);
    let mut rng = SplitMixSnowRng::new(55);

    for step in 0..40usize {
        if step == 10 {
            wave.set_mode(WaveMode::Gray);
        } else if step == 20 {
            wave.set_mode(WaveMode::White);
            snow.piles.on_box.dig(0.0, (sw * 4) as f64, 4.0);
            snow.hand.balls.make(100.0, 140.0, 0.0, -520.0, 600.0, 0.0, &mut snow.drift, &mut rng);
        } else if step == 28 {
            parser.feed(&mut vt, b"\x1b[5;3H\x1b[38;2;240;240;240mEDIT  \xe9\x9b\xaae\xcc\x81\x1b[m");
        } else if step == 32 {
            stack.set_layer_enabled(lw, false);
        } else if step == 36 {
            stack.set_layer_enabled(lw, true);
        }
        if step % 4 == 0 {
            let ev = SgrMouseEvent {
                col_0: (step * 5) % cols,
                row_0: 12,
                button: 3,
                mods: 0,
                phase: SgrMousePhase::Move,
            };
            snow.handle_sgr_mouse(ev, sw, sh, (step as u64) * 32, cols, rows);
        }
        ov.clear();
        let mut ctx = EffectAuthoringContext {
            now_ms: (step as u64) * 16,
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

        wave.rasterize(stack.layer_mut(lw), &mut ov, &vt);
        snow.rasterize(stack.layer_mut(ls), &mut ov, &vt);
        dolphin.rasterize(stack.layer_mut(ld), &mut ov, &vt);
        ball.rasterize(stack.layer_mut(lb), &mut ov, &vt);
        disint.rasterize(stack.layer_mut(lx), &mut ov, &vt);
        let composite = stack.compose_dirty();

        let inc = comp_inc.compose(&vt, composite, &BrailleAdapter, decl, cfg, rest, Some(&ov), false);
        let full = comp_full.compose(&vt, composite, &BrailleAdapter, decl, cfg, rest, Some(&ov), true);
        vt.clear_dirty();
        assert_eq!(
            inc, full,
            "incremental frame diverged from full compose at step {step}"
        );
    }
    assert!(vt.plain_text().contains("DISINTEGRATE ME"));
}

#[test]
fn cave_in_active_interval_matches_full_gauss_seidel_bit_exact() {
    let width = 320;
    let mut piles = SnowPiles::new();
    piles.fit_box(width);
    piles.on_box.grow(0.85);
    let mut ref_pile = piles.on_box.clone();
    let mut fast_pile = piles.on_box.clone();

    // Asymmetric multi-lobe digs.
    for &(a, b, z) in &[(20.0, 65.0, 8.0), (140.0, 175.0, 22.0), (245.0, 290.0, 4.0)] {
        ref_pile.dig(a, b, z);
        fast_pile.dig(a, b, z);
    }

    for _ in 0..8 {
        // Reference unconditional 144-pass Gauss-Seidel relaxation.
        let first = ref_pile.cut_to.iter().position(|v| v.is_finite()).unwrap();
        let last = ref_pile.cut_to.iter().rposition(|v| v.is_finite()).unwrap();
        for i in first..=last {
            if !ref_pile.cut_to[i].is_finite() {
                continue;
            }
            let rem = ref_pile.depth[i] - ref_pile.cut_to[i];
            ref_pile.fall_speed[i] += 4200.0 * 0.016;
            let step = rem.min((170.0 + ref_pile.fall_speed[i]) * 0.016);
            if step > 0.0 {
                ref_pile.depth[i] -= step;
            }
            if step >= rem {
                ref_pile.cut_to[i] = f64::INFINITY;
                ref_pile.fall_speed[i] = 0.0;
            }
        }
        let s0 = first.saturating_sub(50).max(1);
        let s1 = (last + 50).min(ref_pile.width.saturating_sub(1));
        for _ in 0..144 {
            for i in s0..s1 {
                ref_pile.depth[i] = ref_pile.depth[i]
                    .min((ref_pile.depth[i - 1] + ref_pile.depth[i + 1]) * 0.5 + 0.012);
            }
        }
        for i in 0..ref_pile.width {
            let d = ref_pile.depth[i];
            ref_pile.lower(i, d);
        }
        ref_pile.recompute_max();

        // Fast active-interval implementation.
        fast_pile.cave_in(0.016, |_, _, _, _| {});

        assert_eq!(fast_pile.depth, ref_pile.depth, "depth must match bit-exact");
        assert_eq!(fast_pile.stage, ref_pile.stage, "stage must match bit-exact");
        assert_eq!(fast_pile.cut_to, ref_pile.cut_to, "cut_to must match bit-exact");
    }
}
