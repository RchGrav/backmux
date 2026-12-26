//! Standalone tech-demo & benchmark binary for `backmux-engine`.
//!
//! Modes:
//! - `--self-test`: deterministic headless conformance verification
//! - `--bench`: prints `EffectTelemetry` for 1 snowflake on 500k px, dormant
//!   snowbank, articulated-mesh dolphin, and procedural rotating snowball
//! - default: event-driven `libc::poll` interactive terminal showcase
use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter};
use backmux_engine::compositor::{
    apply_contrast_mitigation, highlight_offset_blend, rgb_to_oklab, Capability,
    CapabilityOutcome, CapabilityReport, Compositor, DisruptionPreset, EffectConfig,
    EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinEffect, Effect, SnowEffect, SnowballEffect, WaveEffect, WaveMode,
};
use backmux_engine::pixel_art::{blit_inverse_rotated, PixelSurface};
use backmux_engine::sim::{ClockId, EffectAuthoringContext, SimWorld};
use backmux_engine::vt::{CellBgState, Rgb, VtGrid, VtParser};
use std::io::{self, Read, Write};
use std::time::Instant;

fn run_self_test() -> Result<(), String> {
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
        return Err(format!("blue background destroyed: {:?}", blue_out));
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
    if mid.r < 60 || mid.r > 200 {
        return Err(format!("unexpected highlight midpoint: {:?}", mid));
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
    let report = CapabilityReport::evaluate(decl, cfg, UserRestrictions::from_preset(DisruptionPreset::BackgroundOnly));
    if report.outcome_of(Capability::VisualTextDisintegration) != CapabilityOutcome::DeniedByPolicy {
        return Err("expected VisualTextDisintegration to be DeniedByPolicy".into());
    }
    if report.effect_rejected {
        return Err("default fallback should degrade gracefully rather than reject".into());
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

    // 10. Dual-plane separation: fg Braille never bleeds into letter bg; explicit bg wave lifts gray text.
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
    gsurf.fill_bg_rect(0, 0, 16, 4, Rgb::new(120, 120, 120), 255);
    let f_bg = gcomp.compose(
        &gvt, &gsurf, &BrailleAdapter, EffectDeclaration::background_only(),
        EffectConfig::default(), UserRestrictions::default(), None, true,
    );
    if !f_bg[0].effect_visible || rgb_to_oklab(f_bg[0].fg).l <= rgb_to_oklab(Rgb::new(128, 128, 128)).l {
        return Err(format!("explicit gray wave failed to whiten gray text: {:?}", f_bg[0]));
    }

    // 11. White-on-white never darkens text and feathers 2D region smoothly across word spaces.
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
    let core_space_luma = wf[3 * 24 + 9].bg.r;
    let row_above_luma = wf[2 * 24 + 6].bg.r;
    if !(170..=218).contains(&core_space_luma) || !(row_above_luma > core_space_luma && row_above_luma < 255) {
        return Err(format!("expected smooth 2D cushion (core={core_space_luma}, above={row_above_luma})"));
    }

    println!("backmux-engine --self-test: PASS (11/11 invariants)");
    Ok(())
}

fn run_bench() {
    let vt_blank = VtGrid::new(20, 40);
    let mut ov = VisualOverlay::default();

    // (a) 1 moving snowflake on a 500,000-pixel (1000x500) scene.
    let mut world = SimWorld::new(1000, 500, 7);
    let mut surf = PixelSurface::new(1000, 500);
    let mut snow = SnowEffect::new(1000, 500, 1);
    snow.spawn_single(500.0, 20.0, 4.0, 20.0);
    let t0 = Instant::now();
    {
        let mut ctx = EffectAuthoringContext {
            now_ms: 16,
            dt_s: 0.016,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        snow.tick(&mut ctx);
    }
    let t1 = Instant::now();
    surf.damage.clear();
    snow.rasterize(&mut surf, &mut ov, &vt_blank);
    let t2 = Instant::now();
    println!(
        "[bench 500k px / 1 flake] sim={}us rast={}us active={} dormant={} px_changed={} mem={}KB",
        (t1 - t0).as_micros(),
        (t2 - t1).as_micros(),
        snow.active_objects(),
        snow.dormant_objects(),
        surf.damage.pixels_changed,
        surf.memory_bytes() / 1024
    );

    // (b) Settled dormant snowbank idle tick.
    snow.settle_all_now();
    snow.rasterize(&mut surf, &mut ov, &vt_blank);
    surf.damage.clear();
    let t3 = Instant::now();
    let changed = {
        let mut ctx = EffectAuthoringContext {
            now_ms: 100,
            dt_s: 0.05,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        snow.tick(&mut ctx)
    };
    let t4 = Instant::now();
    println!(
        "[bench dormant snowbank]  sim={}us changed={} active={} dormant={} px_changed={}",
        (t4 - t3).as_micros(),
        changed,
        snow.active_objects(),
        snow.dormant_objects(),
        surf.damage.pixels_changed
    );

    // (c) Articulated-mesh dolphin & (d) procedural rotating snowball.
    let mut small_surf = PixelSurface::new(240, 120);
    let mut sworld = SimWorld::new(240, 120, 99);
    let mut dolphin = DolphinEffect::new(240, 120);
    let mut ball = SnowballEffect::new(240, 120);
    for (label, fx) in [("dolphin mesh", &mut dolphin as &mut dyn Effect), ("snowball proc", &mut ball)] {
        small_surf.damage.clear();
        let a = Instant::now();
        {
            let mut ctx = EffectAuthoringContext {
                now_ms: 33,
                dt_s: 0.033,
                world: &mut sworld,
                pointer_px: None,
                last_key: None,
                reported_damage: Vec::new(),
            };
            fx.tick(&mut ctx);
        }
        let b = Instant::now();
        fx.rasterize(&mut small_surf, &mut ov, &vt_blank);
        let c = Instant::now();
        println!(
            "[bench {:<17}] sim={}us rast={}us active={} px_changed={}",
            label,
            (b - a).as_micros(),
            (c - b).as_micros(),
            fx.active_objects(),
            small_surf.damage.pixels_changed
        );
    }
}

#[cfg(unix)]
struct RawTermGuard {
    orig: libc::termios,
    active: bool,
}

#[cfg(unix)]
impl RawTermGuard {
    fn enter() -> Option<Self> {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) == 0 {
                return None;
            }
            let mut orig = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut orig) != 0 {
                return None;
            }
            let mut raw = orig;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw);
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J");
            let _ = out.flush();
            Some(Self { orig, active: true })
        }
    }
}

#[cfg(unix)]
impl Drop for RawTermGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                let mut out = io::stdout();
                let _ = out.write_all(b"\x1b[?25h\x1b[?1049l");
                let _ = out.flush();
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.orig);
            }
        }
    }
}

fn term_size() -> (usize, usize) {
    #[cfg(unix)]
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_row > 4 && ws.ws_col > 20 {
            return (ws.ws_row as usize, ws.ws_col as usize);
        }
    }
    (36, 110)
}

fn populate_demo_vt(vt: &mut VtGrid) {
    let mut parser = VtParser::new();
    let lines: &[&[u8]] = &[
        b"\x1b[1;38;2;130;210;255mbackmux-engine\x1b[m  standalone pure-Rust VT compositor & 4-layer pixel-art demo",
        b"\x1b[38;2;150;160;175mSimulation -> Pixel-Art -> Compositor -> Output Adapter (zero libvterm, zero C)\x1b[m",
        b"",
        b"\x1b[48;2;16;64;176m\x1b[38;2;235;242;255m EXPLICIT BLUE  \x1b[m  dark effects preserve blue backing without destroying hue",
        b"\x1b[40m\x1b[38;2;195;200;210m EXPLICIT BLACK \x1b[m  SGR 40 stays distinct from default/transparent bg",
        b"\x1b[38;2;128;128;128m GRAY-ON-GRAY   \x1b[m  OKLab lifts foreground toward white when too close",
        b"\x1b[38;2;255;255;255m WHITE-ON-WHITE \x1b[m  pure #FFFFFF wave cushions text region smoothly",
        b"",
        b"  $ cargo test --release -p backmux-engine",
        b"     Compiling backmux-engine v0.1.0 (pure Rust, zero C deps)",
        b"     Finished release [optimized] target(s) in 0.8s",
        b"     test acceptance::ac1_to_ac12 ... \x1b[38;2;120;235;155mok\x1b[m",
        b"",
        b"  [1] Snow  [2] Dolphin  [3] Snowball  [4] Disintegrate  [5] WhiteWave  [a] All",
        b"  [w] Wave(off/white/gray)  [p] Preset  [c] Contrast  [b] Braille/HalfBlock  [q] Quit",
    ];
    for (r, line) in lines.iter().enumerate() {
        if r + 2 >= vt.rows() {
            break;
        }
        let seq = format!("\x1b[{};1H", r + 2);
        parser.feed(vt, seq.as_bytes());
        parser.feed(vt, line);
    }
}

fn run_interactive() -> io::Result<()> {
    #[cfg(unix)]
    let _guard = RawTermGuard::enter();
    let (rows, cols) = term_size();
    let content_rows = rows.saturating_sub(1).max(1);
    let mut use_braille = true;
    let mut preset = DisruptionPreset::BackgroundOnly;
    let mut contrast_on = true;
    let mut wave_mode: Option<WaveMode> = None;
    let mut mode: u8 = 0; // 0 = all fg effects, 1..=5 = single

    let mut vt = VtGrid::new(rows, cols);
    populate_demo_vt(&mut vt);
    let mut parser = VtParser::new();

    let mut world = SimWorld::new(cols * 2, content_rows * 4, 2026);
    let start = Instant::now();
    world.scheduler.register(ClockId::ActiveAnimation, 50, 0, true);

    let mut surf = PixelSurface::new(cols * 2, content_rows * 4);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let mut ov = VisualOverlay::default();

    let mut snow = SnowEffect::new(cols * 2, content_rows * 4, 48);
    let mut dolphin = DolphinEffect::new(cols * 2, content_rows * 4);
    let mut snowball = SnowballEffect::new(cols * 2, content_rows * 4);
    let mut disint = DisintegrateEffect::new(9);
    let mut wave = WaveEffect::new();

    let mut out = io::stdout();
    let mut last_tick_ms = 0u64;

    loop {
        let now_ms = start.elapsed().as_millis() as u64;
        let dt_s = ((now_ms.saturating_sub(last_tick_ms)) as f32 / 1000.0).clamp(0.016, 0.2);
        last_tick_ms = now_ms;

        let f0 = Instant::now();
        ov.clear();
        let mut active = 0usize;
        let mut dormant = 0usize;
        let mut ctx = EffectAuthoringContext {
            now_ms,
            dt_s,
            world: &mut world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        let show = |idx: u8| mode == 0 || mode == idx;
        let active_wave = if mode == 5 {
            Some(WaveMode::White)
        } else {
            wave_mode
        };
        if show(1) { snow.tick(&mut ctx); active += snow.active_objects(); dormant += snow.dormant_objects(); }
        if show(2) { dolphin.tick(&mut ctx); active += dolphin.active_objects(); }
        if show(3) { snowball.tick(&mut ctx); active += snowball.active_objects(); }
        if show(4) { disint.tick(&mut ctx); active += disint.active_objects(); }
        if let Some(wm) = active_wave {
            wave.set_mode(wm);
            wave.tick(&mut ctx);
            active += wave.active_objects();
        }
        let f1 = Instant::now();

        surf.damage.clear();
        if mode != 0 {
            surf.clear_all();
        }
        if active_wave.is_some() { wave.rasterize(&mut surf, &mut ov, &vt); }
        if show(1) { snow.rasterize(&mut surf, &mut ov, &vt); }
        if show(2) { dolphin.rasterize(&mut surf, &mut ov, &vt); }
        if show(3) { snowball.rasterize(&mut surf, &mut ov, &vt); }
        if show(4) { disint.rasterize(&mut surf, &mut ov, &vt); }
        let f2 = Instant::now();

        let adapter: &dyn OutputAdapter = if use_braille { &BrailleAdapter } else { &HalfBlockAdapter };
        let decl = disint.declaration();
        let cfg = EffectConfig {
            apply_contrast_mitigation: contrast_on,
            allow_visual_text_displacement: true,
            allow_visual_text_disintegration: true,
            ..Default::default()
        };
        let restrictions = UserRestrictions::from_preset(preset);

        comp.telemetry.active_objects = active;
        comp.telemetry.dormant_objects = dormant;
        comp.telemetry.sim_time_ns = (f1 - f0).as_nanos() as u64;
        comp.telemetry.raster_time_ns = (f2 - f1).as_nanos() as u64;
        comp.telemetry.cpu_time_ns = (f2 - f0).as_nanos() as u64;
        comp.telemetry.pixels_changed = surf.damage.pixels_changed;

        let wave_label = match active_wave {
            None => "off",
            Some(WaveMode::White) => "white",
            Some(WaveMode::Gray) => "gray",
        };
        let hud_inner = format!(
            " {} | {:?} | wave:{} | contrast:{} | {}",
            adapter.name(),
            preset,
            wave_label,
            if contrast_on { "on" } else { "off" },
            comp.telemetry.format_hud()
        );
        let max_hud = cols.saturating_sub(2);
        let hud_clipped: String = hud_inner.chars().take(max_hud).collect();
        let hud = format!(
            "\x1b[{};1H\x1b[48;2;24;34;48m\x1b[38;2;215;226;240m{:<width$}\x1b[m",
            rows,
            hud_clipped,
            width = max_hud
        );
        parser.feed(&mut vt, hud.as_bytes());

        let frame = comp.compose(&vt, &surf, adapter, decl, cfg, restrictions, Some(&ov), false);
        let (ansi, emitted) = emitter.emit(frame, None);
        comp.telemetry.cells_emitted = emitted;
        out.write_all(ansi.as_bytes())?;
        out.flush()?;

        // Event-driven wait via libc::poll bounded by scheduler.next_due_ms (zero busy-wait).
        let _ = world.scheduler.take_due(now_ms);
        let timeout_ms = world.scheduler.next_due_ms(now_ms).unwrap_or(50).min(200) as i32;
        #[cfg(unix)]
        {
            let mut pfd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                let mut buf = [0u8; 8];
                let n = io::stdin().read(&mut buf)?;
                for &b in &buf[..n] {
                    match b {
                        b'q' | b'Q' | 0x03 => return Ok(()),
                        b'1' => mode = 1,
                        b'2' => mode = 2,
                        b'3' => mode = 3,
                        b'4' => mode = 4,
                        b'5' => {
                            mode = 5;
                            wave.set_mode(WaveMode::White);
                        }
                        b'a' | b'A' => mode = 0,
                        b'w' | b'W' => {
                            wave_mode = match wave_mode {
                                None => {
                                    wave.set_phase(0.32);
                                    Some(WaveMode::White)
                                }
                                Some(WaveMode::White) => Some(WaveMode::Gray),
                                Some(WaveMode::Gray) => {
                                    if mode != 5 {
                                        surf.clear_bg();
                                    }
                                    None
                                }
                            };
                        }
                        b'b' | b'B' => {
                            use_braille = !use_braille;
                            emitter.invalidate();
                        }
                        b'c' | b'C' => contrast_on = !contrast_on,
                        b'p' | b'P' => {
                            preset = match preset {
                                DisruptionPreset::BackgroundOnly => DisruptionPreset::VisualEffects,
                                DisruptionPreset::VisualEffects => DisruptionPreset::Unrestricted,
                                DisruptionPreset::Unrestricted => DisruptionPreset::BackgroundOnly,
                            };
                        }
                        _ => {}
                    }
                }
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--self-test") {
        if let Err(e) = run_self_test() {
            eprintln!("backmux-engine --self-test: FAIL: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--bench") {
        run_bench();
        return;
    }
    if let Err(e) = run_interactive() {
        eprintln!("backmux-engine demo error: {e}");
        std::process::exit(1);
    }
}
