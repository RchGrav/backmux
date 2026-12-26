//! Stage 2 tests: live resize drift preservation, snowfall cessation, wind
//! clamping, `VtGrid` ledge snow-caps, authentic 8-pose curved-spine dolphin,
//! smooth `C²` wave gradient, and `VtGrid`-sampling particle effects.
use backmux_engine::adapter::BrailleAdapter;
use backmux_engine::compositor::{
    Compositor, DisruptionPreset, EffectConfig, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinBody, DolphinEffect, Effect, GalaxyEffect, GravityEffect,
    WaveEffect, WaveMode, DOLPHIN,
};
use backmux_engine::pixel_art::PixelSurface;
use backmux_engine::sim::{EffectAuthoringContext, SimWorld};
use backmux_engine::snow_scene::{SnowSceneEffect, SnowSeverity};
use backmux_engine::vt::{Rgb, VtGrid, VtParser};

fn step_effect(fx: &mut impl Effect, world: &mut SimWorld, ticks: usize, dt_s: f32) {
    for i in 0..ticks {
        let mut ctx = EffectAuthoringContext {
            now_ms: (i as u64 + 1) * 16,
            dt_s,
            world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        fx.tick(&mut ctx);
    }
}

#[test]
fn snow_resize_and_cessation_preserve_drifts() {
    let mut snow = SnowSceneEffect::new(160, 80, 2026);
    snow.set_severity(SnowSeverity::Heavy);
    snow.prewarm_seconds(60.0);
    snow.spawn_demo_snowman(0.5);
    let before_sum = snow.snow_depth_sum();
    assert!(before_sum > 10.0, "expected prewarmed drift > 10.0, got {before_sum}");

    // Cessation stops snowfall without wiping accumulated snow.
    snow.set_severity(SnowSeverity::Off);
    assert!(!snow.is_snowing());
    assert!((snow.snow_depth_sum() - before_sum).abs() < 1e-6);

    // Wind clamps cleanly to [-1.0, 1.0].
    snow.set_wind(3.5);
    assert_eq!(snow.signed_wind, 1.0);
    snow.set_wind(-9.0);
    assert_eq!(snow.signed_wind, -1.0);

    // Resize preserves drifts and snowballs across viewport changes.
    snow.resize(220, 120);
    let after_sum = snow.snow_depth_sum();
    assert!(after_sum > 10.0, "expected drifts preserved after resize, got {after_sum}");
    assert!(!snow.hand.balls.all.is_empty(), "expected snowman balls preserved after resize");
}

#[test]
fn snow_lands_on_vt_ledges_and_skips_hud_row() {
    let mut vt = VtGrid::new(12, 40);
    let mut parser = VtParser::new();
    parser.feed(&mut vt, b"\x1b[5;6H=====LEDGE=====");
    parser.feed(&mut vt, b"\x1b[12;1HHUD BAR SHOULD NOT CATCH SNOW");

    let (sw, sh) = (80, 44); // 11 content rows * 4 px
    let mut snow = SnowSceneEffect::new(sw, sh, 7);
    snow.set_severity(SnowSeverity::Blizzard);
    let mut surf = PixelSurface::new(sw, sh);
    let mut ov = VisualOverlay::default();
    let mut world = SimWorld::new(sw, sh, 7);

    snow.rasterize(&mut surf, &mut ov, &vt);
    // Drop flakes directly onto the ledge pixels (col 5..20 => x=10..40).
    for x in 10..40 {
        assert!(snow.ledges.try_land(x, 10.0, 18.0), "expected ledge at x={x} row 5");
    }
    // Space cell before the ledge must not catch snow.
    assert!(!snow.ledges.try_land(4, 10.0, 18.0));
    // HUD row (row 12 -> y=44) must never register as a ledge.
    assert!(!snow.ledges.try_land(10, 40.0, 46.0));
    assert!(snow.ledge_snow_pixels() > 0);

    step_effect(&mut snow, &mut world, 5, 0.016);
    snow.rasterize(&mut surf, &mut ov, &vt);
    let mut painted_cap = false;
    for x in 10..40 {
        if surf.get(x, 15).1 > 0 {
            painted_cap = true;
            break;
        }
    }
    assert!(painted_cap, "expected snow cap pixel drawn above row 5 ledge");
}

#[test]
fn dolphin_eight_pose_rotation_and_resize() {
    assert_eq!(DOLPHIN.len(), 8);
    let mut body = DolphinBody {
        x: 32.0,
        y: 20.0,
        heading: 0.45,
        bend: 0.35,
        phase: 0.25,
        mirrored: false,
        scale: 1.5,
    };
    let mut covered = 0usize;
    body.paint(|_, _, cov| {
        if cov >= 48 {
            covered += 1;
        }
    });
    assert!(covered > 15, "expected substantial curved-spine coverage, got {covered}");

    body.mirrored = true;
    body.heading = -0.8;
    body.bend = -0.5;
    let mut mirrored_cov = 0usize;
    body.paint(|_, _, cov| {
        if cov >= 48 {
            mirrored_cov += 1;
        }
    });
    assert!(mirrored_cov > 15);

    let mut fx = DolphinEffect::new(120, 60);
    let mut world = SimWorld::new(120, 60, 1);
    let mut surf = PixelSurface::new(120, 60);
    let mut ov = VisualOverlay::default();
    step_effect(&mut fx, &mut world, 10, 0.016);
    fx.resize(180, 90);
    let mut surf2 = PixelSurface::new(180, 90);
    step_effect(&mut fx, &mut world, 5, 0.016);
    fx.rasterize(&mut surf, &mut ov, &VtGrid::new(15, 60));
    fx.rasterize(&mut surf2, &mut ov, &VtGrid::new(22, 90));
    assert!(surf2.has_any_fg());
}

#[test]
fn wave_gradient_is_smooth_without_hard_cliff() {
    let mut wave = WaveEffect::new();
    wave.set_mode(WaveMode::White);
    wave.set_phase(0.5);
    let mut surf = PixelSurface::new(120, 8);
    let mut ov = VisualOverlay::default();
    wave.rasterize(&mut surf, &mut ov, &VtGrid::new(2, 60));

    let mut mid_tones = 0usize;
    let mut max_step = 0i32;
    let mut prev_l: Option<i32> = None;
    for x in 0..120 {
        let (c, a) = surf.get_bg(x, 0);
        let eff_l = if a == 0 { 0i32 } else { (c.r as i32 * a as i32) / 255 };
        if (40..=210).contains(&eff_l) {
            mid_tones += 1;
        }
        if let Some(p) = prev_l {
            max_step = max_step.max((eff_l - p).abs());
        }
        prev_l = Some(eff_l);
    }
    assert!(mid_tones >= 16, "expected smooth intermediate tones, got {mid_tones}");
    assert!(max_step <= 45, "expected no hard white-to-black cliff, max_step={max_step}");
}

#[test]
fn particle_effects_sample_vt_and_keep_canonical_grid_intact() {
    let mut vt = VtGrid::new(12, 48);
    let mut parser = VtParser::new();
    parser.feed(&mut vt, b"\x1b[3;4H\x1b[38;2;240;245;255mHELLO BACKMUX\x1b[m");
    parser.feed(&mut vt, b"\x1b[4;4H\x1b[38;2;140;210;255mPARTICLE DEMO\x1b[m");
    let before = vt.get(2, 3).unwrap().ch;
    let (sw, sh) = (96, 48);
    let mut world = SimWorld::new(sw, sh, 1);
    let mut ov = VisualOverlay::default();

    let mut disint = DisintegrateEffect::new(2);
    let mut sd = PixelSurface::new(sw, sh);
    disint.rasterize(&mut sd, &mut ov, &vt);
    assert!(disint.particle_count() > 0);
    step_effect(&mut disint, &mut world, 60, 0.016);
    ov.clear();
    disint.rasterize(&mut sd, &mut ov, &vt);
    assert!(sd.has_any_fg());
    assert!(!ov.hidden_cells.is_empty(), "disintegrate must hide displaced cells");
    let mut comp = Compositor::new(12, 48);
    let cfg = EffectConfig {
        allow_visual_text_displacement: true,
        allow_visual_text_disintegration: true,
        ..Default::default()
    };
    let rest = UserRestrictions::from_preset(DisruptionPreset::VisualEffects);
    let frame_d = comp.compose(&vt, &sd, &BrailleAdapter, disint.declaration(), cfg, rest, Some(&ov), true);
    let (hr, hc) = ov.hidden_cells[0];
    assert_ne!(frame_d[hr * 48 + hc].ch, vt.get(hr, hc).unwrap().ch);

    let mut gravity = GravityEffect::new();
    let mut sg = PixelSurface::new(sw, sh);
    ov.clear();
    gravity.rasterize(&mut sg, &mut ov, &vt);
    assert!(gravity.particle_count() > 0);
    step_effect(&mut gravity, &mut world, 60, 0.016);
    ov.clear();
    gravity.rasterize(&mut sg, &mut ov, &vt);
    assert!(sg.has_any_fg());
    assert!(!ov.hidden_cells.is_empty(), "gravity must hide displaced cells");
    let frame_g = comp.compose(&vt, &sg, &BrailleAdapter, gravity.declaration(), cfg, rest, Some(&ov), true);
    let (gr, gc) = ov.hidden_cells[0];
    assert_ne!(frame_g[gr * 48 + gc].ch, vt.get(gr, gc).unwrap().ch);

    let mut galaxy = GalaxyEffect::new();
    let mut sx = PixelSurface::new(sw, sh);
    ov.clear();
    galaxy.rasterize(&mut sx, &mut ov, &vt);
    assert!(galaxy.particle_count() > 0);
    step_effect(&mut galaxy, &mut world, 60, 0.016);
    ov.clear();
    galaxy.rasterize(&mut sx, &mut ov, &vt);
    assert!(sx.has_any_fg());
    assert!(!ov.hidden_cells.is_empty(), "galaxy must hide displaced cells");
    let frame_x = comp.compose(&vt, &sx, &BrailleAdapter, galaxy.declaration(), cfg, rest, Some(&ov), true);
    let (xr, xc) = ov.hidden_cells[0];
    assert_ne!(frame_x[xr * 48 + xc].ch, vt.get(xr, xc).unwrap().ch);

    // Canonical VT text must remain completely untouched.
    assert_eq!(vt.get(2, 3).unwrap().ch, before);
    assert_eq!(vt.get(2, 3).unwrap().fg, Rgb::new(240, 245, 255));
}
