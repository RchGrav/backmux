//! Acceptance criteria AC-1 through AC-12 from `docs/effects-engine-spec.md`.
use backmux_engine::adapter::{BrailleAdapter, HalfBlockAdapter, OutputAdapter};
use backmux_engine::compositor::{
    apply_contrast_mitigation, highlight_offset_blend, rgb_to_oklab, Capability,
    CapabilityOutcome, CapabilityReport, Compositor, DisruptionPreset, EffectConfig,
    EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{DisintegrateEffect, DolphinEffect, Effect, SnowEffect, SnowballEffect};
use backmux_engine::pixel_art::{add_blank_margin, blit_inverse_rotated, PixelSurface};
use backmux_engine::sim::{ClockId, EffectAuthoringContext, SimWorld};
use backmux_engine::vt::{CellBgState, GroundTruthCell, Rgb, VtGrid, VtParser};

#[test]
fn ac1_five_state_background_and_explicit_black_distinction() {
    let mut vt = VtGrid::new(4, 24);
    let mut parser = VtParser::new();
    parser.feed(&mut vt, b"\x1b[40mA\x1b[48;2;10;20;30mB\x1b[mC");
    assert_eq!(vt.get(0, 0).unwrap().bg, CellBgState::ExplicitBlack);
    assert_eq!(vt.get(0, 1).unwrap().bg, CellBgState::ExplicitRgb(Rgb::new(10, 20, 30)));
    assert_eq!(vt.get(0, 2).unwrap().bg, CellBgState::TerminalDefault);
    assert_ne!(CellBgState::ExplicitBlack, CellBgState::TerminalDefault);
    assert_ne!(CellBgState::ExplicitBlack, CellBgState::Transparent);
    assert_ne!(CellBgState::ExplicitBlack, CellBgState::Unknown);
}

#[test]
fn ac2_default_rendering_preserves_glyphs_behind_text() {
    let mut vt = VtGrid::new(4, 16);
    VtParser::new().feed(&mut vt, b"Hello World");
    let mut surf = PixelSurface::new(32, 16);
    for y in 0..16 {
        for x in 0..32 {
            surf.set(x, y, Rgb::new(40, 80, 130), 255);
        }
    }
    let mut comp = Compositor::new(4, 16);
    let frame = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    let rendered: String = frame.iter().take(11).map(|c| c.ch).collect();
    assert_eq!(&rendered[..5], "Hello");
    assert_eq!(frame[5].ch, '⣿');
    assert!(rendered.ends_with("World"));
    // Foreground-only Braille pixels are occluded behind occupied letters (never bleed into bg).
    assert_eq!(frame[0].bg, vt.default_bg);
    assert!(!frame[0].effect_visible);
    assert_eq!(frame[6].bg, vt.default_bg);
    assert!(!frame[6].effect_visible);
    // Space cells show Braille foreground dots over unchanged background.
    assert_eq!(frame[5].bg, vt.default_bg);
    assert!(frame[5].effect_visible);
    assert_eq!(frame[14].bg, vt.default_bg);
    assert!(frame[14].effect_visible);

    // Explicit background canvas (e.g. grayscale wave) DOES apply behind letters and whitens gray text.
    let mut gvt = VtGrid::new(2, 12);
    VtParser::new().feed(&mut gvt, b"\x1b[38;2;128;128;128mGrayWave\x1b[m");
    let mut gsurf = PixelSurface::new(24, 8);
    gsurf.fill_bg_rect(0, 0, 16, 4, Rgb::new(120, 120, 120), 255);
    let wave_frame = comp.compose(
        &gvt,
        &gsurf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert!(wave_frame[0].effect_visible);
    assert_ne!(wave_frame[0].bg, gvt.default_bg);
    assert!(rgb_to_oklab(wave_frame[0].fg).l > rgb_to_oklab(Rgb::new(128, 128, 128)).l);

    // Once the wave clears, original gray fg and default bg are restored from VtGrid.
    gsurf.clear_bg();
    let cleared = comp.compose(
        &gvt,
        &gsurf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert!(!cleared[0].effect_visible);
    assert_eq!(cleared[0].fg, Rgb::new(128, 128, 128));
    assert_eq!(cleared[0].bg, gvt.default_bg);
}

#[test]
fn ac3_explicit_black_exception_never_triggers_mitigation() {
    let orig_fg = Rgb::new(140, 140, 140);
    let (fg, bg, mitigated) = apply_contrast_mitigation(
        orig_fg,
        CellBgState::ExplicitBlack,
        Rgb::BLACK,
        Rgb::new(20, 24, 30),
        true,
    );
    assert!(!mitigated);
    assert_eq!(fg, orig_fg);
    assert_eq!(bg, Rgb::BLACK);
}

#[test]
fn ac4_blue_backed_text_under_dark_effect_preserves_blue() {
    let blue = Rgb::new(0, 68, 204);
    let (fg, bg, _) = apply_contrast_mitigation(
        Rgb::new(225, 232, 245),
        CellBgState::ExplicitRgb(blue),
        Rgb::new(12, 16, 22),
        Rgb::new(18, 22, 28),
        true,
    );
    assert!(bg.b > bg.r && bg.b > bg.g, "expected blue dominant bg, got {bg:?}");
    assert!((rgb_to_oklab(fg).l - rgb_to_oklab(bg).l).abs() >= 0.30);
}

#[test]
fn ac5_gray_on_gray_lifts_text_toward_white() {
    let gray_fg = Rgb::new(126, 126, 126);
    let gray_bg = Rgb::new(118, 118, 118);
    let (fg, bg, mitigated) = apply_contrast_mitigation(
        gray_fg,
        CellBgState::TerminalDefault,
        gray_bg,
        Rgb::new(18, 22, 28),
        true,
    );
    assert!(mitigated);
    let fg_l = rgb_to_oklab(fg).l;
    let bg_l = rgb_to_oklab(bg).l;
    assert!(fg_l > rgb_to_oklab(gray_fg).l);
    assert!(fg_l >= bg_l + 0.17, "expected fg >= bg + 1 shade, got fg={fg_l:.3} bg={bg_l:.3}");
    assert!(bg_l <= rgb_to_oklab(gray_bg).l);
}

#[test]
fn ac13_white_on_white_never_darkens_text_and_feathers_2d_region() {
    let mut vt = VtGrid::new(8, 24);
    let mut parser = VtParser::new();
    parser.feed(&mut vt, b"\x1b[4;5H\x1b[38;2;255;255;255mLOREM IPSUM\x1b[m");
    let mut surf = PixelSurface::new(48, 32);
    surf.fill_bg_rect(0, 0, 48, 32, Rgb::WHITE, 255);
    let mut comp = Compositor::new(8, 24);
    let frame = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    let cols = 24;
    // White text is NEVER darkened.
    for c in 4..15 {
        if c == 9 {
            continue;
        }
        assert_eq!(frame[3 * cols + c].fg, Rgb::WHITE, "letter col {c} was darkened");
    }
    // Core bg under LOREM, IPSUM, and internal space (col 9) forms one unified cushion.
    let core_space = frame[3 * cols + 9].bg.r;
    assert!((180..=212).contains(&core_space), "unexpected core space luma: {core_space}");
    assert!((180..=212).contains(&frame[3 * cols + 4].bg.r));
    assert!((180..=212).contains(&frame[3 * cols + 14].bg.r));
    // Neighboring rows (2 and 4) and side margins (cols 3 and 15) feather smoothly.
    let above = frame[2 * cols + 6].bg.r;
    let below = frame[4 * cols + 6].bg.r;
    let left_m = frame[3 * cols + 3].bg.r;
    let right_m = frame[3 * cols + 15].bg.r;
    for (label, v) in [("above", above), ("below", below), ("left", left_m), ("right", right_m)] {
        assert!(
            v > core_space && v < 255,
            "expected smooth feather at {label} ({v}) strictly between core ({core_space}) and 255"
        );
    }
    // Far cells remain untouched pure white.
    assert_eq!(frame[22].bg, Rgb::WHITE);
    assert_eq!(frame[3 * cols + 22].bg, Rgb::WHITE);

    // Dark gray text under white bg is lifted to white rather than darkened.
    let (lifted_fg, suppressed_bg, mitigated) = apply_contrast_mitigation(
        Rgb::new(80, 80, 80),
        CellBgState::TerminalDefault,
        Rgb::WHITE,
        Rgb::new(18, 22, 28),
        true,
    );
    assert!(mitigated);
    assert!(rgb_to_oklab(lifted_fg).l > 0.96, "expected dark text lifted to white, got {lifted_fg:?}");
    assert!(suppressed_bg.r < 220, "expected bg suppressed beneath white ceiling, got {suppressed_bg:?}");
}

#[test]
fn ac6_highlight_offset_blends_perceptual_middle_ground() {
    let mid = highlight_offset_blend(Rgb::new(10, 10, 10), Rgb::new(240, 240, 240), 0.5);
    assert!((90..=170).contains(&mid.r), "got {mid:?}");
    assert_eq!(mid.r, mid.g);
    assert_eq!(mid.g, mid.b);
}

#[test]
fn ac7_dynamic_blacklist_denies_disruption_without_elevation() {
    let mut vt = VtGrid::new(4, 16);
    VtParser::new().feed(&mut vt, b"KeepMeIntact");
    let before = vt.plain_text();

    let mut fx = DisintegrateEffect::new(0);
    let mut world = SimWorld::new(32, 16, 1);
    let mut surf = PixelSurface::new(32, 16);
    let mut ov = VisualOverlay::default();
    let mut ctx = EffectAuthoringContext {
        now_ms: 16,
        dt_s: 0.05,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    fx.tick(&mut ctx);
    fx.rasterize(&mut surf, &mut ov, &vt);

    let mut comp = Compositor::new(4, 16);
    let cfg = EffectConfig {
        allow_visual_text_displacement: true,
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    let frame = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        fx.declaration(),
        cfg,
        UserRestrictions::from_preset(DisruptionPreset::BackgroundOnly),
        Some(&ov),
        true,
    );
    let rendered: String = frame.iter().take(12).map(|c| c.ch).collect();
    let report = comp.last_report.as_ref().unwrap();
    assert_eq!(report.outcome_of(Capability::VisualTextDisintegration), CapabilityOutcome::DeniedByPolicy);
    assert_eq!(report.outcome_of(Capability::VisualTextDisplacement), CapabilityOutcome::DeniedByPolicy);
    assert!(!report.warnings.is_empty());
    assert_eq!(rendered, "KeepMeIntact");
    assert_eq!(vt.plain_text(), before);
}

#[test]
fn ac8_visual_disintegration_enabled_keeps_vt_ground_truth_intact() {
    let mut vt = VtGrid::new(4, 16);
    VtParser::new().feed(&mut vt, b"KeepMeIntact");
    let before = vt.plain_text();

    let mut fx = DisintegrateEffect::new(0);
    let mut world = SimWorld::new(32, 16, 1);
    let mut surf = PixelSurface::new(32, 16);
    let mut ov = VisualOverlay::default();
    let mut ctx = EffectAuthoringContext {
        now_ms: 16,
        dt_s: 0.05,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    fx.tick(&mut ctx);
    fx.rasterize(&mut surf, &mut ov, &vt);

    let mut comp = Compositor::new(4, 16);
    let cfg = EffectConfig {
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    let frame = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        fx.declaration(),
        cfg,
        UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
        Some(&ov),
        true,
    );
    // At least one character visually disintegrated/hidden while VT stays intact.
    assert!(frame.iter().take(12).any(|c| c.ch == ' '));
    assert_eq!(vt.plain_text(), before);

    // TerminalContentMutation is denied under VisualEffects even when declared+enabled,
    // and allowed ONLY when declared, enabled, AND Unrestricted.
    let mut_decl = EffectDeclaration {
        can_background_animation: true,
        can_terminal_content_mutation: true,
        ..Default::default()
    };
    let mut_cfg = EffectConfig {
        allow_terminal_content_mutation: true,
        ..Default::default()
    };
    let denied = CapabilityReport::evaluate(
        mut_decl,
        mut_cfg,
        UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
    );
    assert_eq!(
        denied.outcome_of(Capability::TerminalContentMutation),
        CapabilityOutcome::DeniedByPolicy
    );
    let allowed = CapabilityReport::evaluate(
        mut_decl,
        mut_cfg,
        UserRestrictions::from_preset(DisruptionPreset::Unrestricted),
    );
    assert_eq!(
        allowed.outcome_of(Capability::TerminalContentMutation),
        CapabilityOutcome::Allowed
    );
}

#[test]
fn ac9_passthrough_transparent_cell_exposes_effect() {
    let mut vt = VtGrid::new(2, 4);
    // Occupied 'X' with Transparent bg preserves 'X' and exposes explicit bg_pixels when allowed.
    vt.set(0, 0, GroundTruthCell {
        ch: 'X',
        fg: Rgb::WHITE,
        fg_is_default: false,
        bg: CellBgState::Transparent,
        attrs: Default::default(),
        width: 1,
    });
    // Empty ' ' with Transparent bg exposes foreground Braille dots when allowed.
    vt.set(0, 1, GroundTruthCell {
        ch: ' ',
        fg: Rgb::WHITE,
        fg_is_default: false,
        bg: CellBgState::Transparent,
        attrs: Default::default(),
        width: 1,
    });
    let mut surf = PixelSurface::new(8, 8);
    surf.fill_bg_rect(0, 0, 2, 4, Rgb::new(40, 90, 160), 255);
    surf.set(2, 0, Rgb::new(80, 180, 240), 255);
    let mut comp = Compositor::new(2, 4);
    let frame = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        EffectConfig::default(),
        UserRestrictions::default(),
        None,
        true,
    );
    assert_eq!(frame[0].ch, 'X');
    assert!(frame[0].effect_visible);
    assert!(frame[1].effect_visible);
    assert_ne!(frame[1].ch, ' ');

    let blocked_cfg = EffectConfig {
        use_passthrough_transparency: false,
        ..Default::default()
    };
    let blocked = comp.compose(
        &vt,
        &surf,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        blocked_cfg,
        UserRestrictions::default(),
        None,
        true,
    );
    assert_eq!(blocked[0].ch, 'X');
    assert!(!blocked[0].effect_visible);
    assert_eq!(blocked[1].ch, ' ');
    assert!(!blocked[1].effect_visible);
}

#[test]
fn ac10_blank_margin_and_hole_free_rotation() {
    let mut raw = PixelSurface::new(8, 8);
    for y in 0..8 {
        for x in 0..8 {
            raw.set(x, y, Rgb::new(240, 120, 60), 255);
        }
    }
    let framed = add_blank_margin(&raw);
    assert_eq!(framed.width(), 10);
    assert_eq!(framed.height(), 10);
    assert_eq!(framed.get(0, 0).1, 0);
    assert_eq!(framed.get(9, 9).1, 0);

    let mut dst = PixelSurface::new(24, 24);
    blit_inverse_rotated(&mut dst, &raw, 12.0, 12.0, 0.785, 1.0);
    for y in 10..14 {
        for x in 10..14 {
            assert!(dst.get(x, y).1 > 0, "unexpected hole at ({x},{y})");
        }
    }
}

#[test]
fn ac11_dormant_snowbank_has_zero_recurring_work() {
    let vt = VtGrid::new(10, 40);
    let mut world = SimWorld::new(80, 40, 123);
    world.scheduler.register(ClockId::SlowSnowfall, 50, 0, true);
    world.scheduler.register(ClockId::CollisionSubstep, 4, 0, true);

    let mut snow = SnowEffect::new(80, 40, 1);
    snow.spawn_single(15.0, 38.0, 0.0, 12.0);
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
    assert!(snow.tick(&mut ctx));
    snow.rasterize(&mut surf, &mut ov, &vt);
    assert_eq!(snow.active_objects(), 0);
    assert!(snow.dormant_objects() > 0);

    surf.damage.clear();
    let mut idle_ctx = EffectAuthoringContext {
        now_ms: 100,
        dt_s: 0.05,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    assert!(!snow.tick(&mut idle_ctx));
    snow.rasterize(&mut surf, &mut ov, &vt);
    assert_eq!(surf.damage.pixels_changed, 0);
    assert!(world.scheduler.next_due_ms(100).is_none());

    // Sparse 500,000-pixel (1000x500) single-snowflake invariant.
    let mut big_world = SimWorld::new(1000, 500, 7);
    let mut big_surf = PixelSurface::new(1000, 500);
    let mut big_snow = SnowEffect::new(1000, 500, 1);
    big_snow.spawn_single(500.0, 20.0, 4.0, 20.0);
    let mut big_ctx = EffectAuthoringContext {
        now_ms: 16,
        dt_s: 0.016,
        world: &mut big_world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    assert!(big_snow.tick(&mut big_ctx));
    big_surf.damage.clear();
    big_snow.rasterize(&mut big_surf, &mut ov, &vt);
    assert_eq!(big_snow.active_objects(), 1);
    assert!(
        big_surf.damage.pixels_changed <= 2,
        "expected <=2 changed pixels for 1 snowflake on 500k px, got {}",
        big_surf.damage.pixels_changed
    );
}

#[test]
fn ac12_adapter_independence_braille_vs_halfblock_and_mesh_snowball() {
    let vt = VtGrid::new(16, 40);
    let mut world = SimWorld::new(80, 64, 5);
    let mut surf = PixelSurface::new(80, 64);
    let mut ov = VisualOverlay::default();
    let mut dolphin = DolphinEffect::new(80, 64);
    let mut ball = SnowballEffect::new(80, 64);
    let mut ctx = EffectAuthoringContext {
        now_ms: 50,
        dt_s: 0.05,
        world: &mut world,
        pointer_px: None,
        last_key: None,
        reported_damage: Vec::new(),
    };
    assert!(dolphin.tick(&mut ctx));
    assert!(ball.tick(&mut ctx));
    dolphin.rasterize(&mut surf, &mut ov, &vt);
    ball.rasterize(&mut surf, &mut ov, &vt);
    assert!(surf.damage.pixels_changed > 20);

    let b = BrailleAdapter.encode_cell(&surf, 8, 28, vt.default_bg);
    let h = HalfBlockAdapter.encode_cell(&surf, 17, 56, vt.default_bg);
    assert_ne!(b.ch, ' ', "expected Braille glyph from shared surface");
    assert_ne!(h.ch, ' ', "expected HalfBlock glyph from shared surface");
}
