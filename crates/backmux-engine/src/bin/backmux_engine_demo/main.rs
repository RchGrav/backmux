//! Standalone interactive tech-demo & benchmark binary for `backmux-engine`.
//!
//! Uses a 5-layer `LayerStack`, SGR any-event mouse tracking (`?1003h`/`?1006h`),
//! fixed monotonic `16 ms` physics steps (`62.5 Hz`), separate `32 ms` render
//! cadence (`31.25 Hz`), secondary-only grab/throw, and active-only
//! `EffectDeclaration::union`.
mod checks;

use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter};
use backmux_engine::compositor::{
    Compositor, DisruptionPreset, EffectConfig, EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinEffect, Effect, SnowballEffect, WaveEffect, WaveMode,
};
use backmux_engine::pixel_art::LayerStack;
use backmux_engine::sim::{EffectAuthoringContext, SimWorld};
use backmux_engine::snow_scene::{SgrMouseParser, SnowSceneEffect};
use backmux_engine::vt::{VtGrid, VtParser};
use std::io::{self, Read, Write};
use std::time::Instant;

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
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1006h\x1b[2J");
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
                let _ = out.write_all(b"\x1b[?1003l\x1b[?1006l\x1b[?25h\x1b[?1049l");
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
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0
            && ws.ws_row > 4
            && ws.ws_col > 20
        {
            return (ws.ws_row as usize, ws.ws_col as usize);
        }
    }
    (34, 110)
}

fn populate_demo_vt(vt: &mut VtGrid) {
    let mut parser = VtParser::new();
    let lines: &[&[u8]] = &[
        b"\x1b[1;38;2;130;210;255mbackmux-engine\x1b[m  pure-Rust VT compositor + interactive snow physics",
        b"\x1b[38;2;150;160;175mLayerStack -> TileDamage -> Suppression -> CellBitset -> emit_dirty\x1b[m",
        b"",
        b"\x1b[48;2;16;64;176m\x1b[38;2;235;242;255m EXPLICIT BLUE  \x1b[m  dark effects preserve blue backing without destroying hue",
        b"\x1b[40m\x1b[38;2;195;200;210m EXPLICIT BLACK \x1b[m  SGR 40 stays distinct from default/transparent bg",
        b"\x1b[38;2;128;128;128m GRAY-ON-GRAY   \x1b[m  OKLab lifts foreground toward white when too close",
        b"\x1b[38;2;255;255;255m WHITE-ON-WHITE \x1b[m  pure #FFFFFF wave cushions text region smoothly",
        b"",
        b"  Mouse: move to wake/plow snow, right-drag to grab/stack/throw/base-tug snowman",
        b"  [1] SnowScene  [2] Dolphin  [3] Snowball  [4] Disintegrate  [5] WhiteWave  [a] All",
        b"  [m] ThrowBall  [s] Storm  [w] Wave  [p] Policy  [c] Contrast  [b] Braille/Half  [q] Quit",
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

#[derive(Default)]
struct SceneClock {
    ms: u64,
}

impl SceneClock {
    // Keep the fractional remainder against the monotonic epoch.
    fn advance(&mut self, now: u64) -> std::ops::RangeInclusive<u64> {
        let first = self.ms / 16 + 1;
        self.ms = now / 16 * 16;
        first..=self.ms / 16
    }
}

#[test]
fn mouse_wakeups_do_not_change_steps() {
    let ticks = |times: Vec<u64>| {
        let mut clock = SceneClock::default();
        times.into_iter().flat_map(|ms| clock.advance(ms)).collect::<Vec<_>>()
    };
    let expected = (1..=125).collect::<Vec<_>>();
    assert_eq!(ticks((0..=2000).flat_map(|t| [t, t]).collect()), expected);
    assert_eq!(ticks(vec![0, 15, 16, 33, 127, 1999, 2000]), expected);
}

#[allow(clippy::too_many_arguments)]
fn step_effects(
    ticks: std::ops::RangeInclusive<u64>,
    world: &mut SimWorld,
    ov: &mut VisualOverlay,
    wave: &mut WaveEffect,
    snow: &mut SnowSceneEffect,
    dolphin: &mut DolphinEffect,
    snowball: &mut SnowballEffect,
    disint: &mut DisintegrateEffect,
    active_wave: Option<WaveMode>,
    show_snow: bool,
    show_dolphin: bool,
    show_ball: bool,
    show_disint: bool,
    active_decls: &mut Vec<EffectDeclaration>,
) -> (usize, usize) {
    let mut active = 0usize;
    let mut dormant = 0usize;
    for step_ms in ticks {
        ov.clear();
        active = 0;
        dormant = 0;
        active_decls.clear();
        let mut ctx = EffectAuthoringContext {
            now_ms: step_ms * 16,
            dt_s: 0.016,
            world,
            pointer_px: None,
            last_key: None,
            reported_damage: Vec::new(),
        };
        if let Some(wm) = active_wave {
            wave.set_mode(wm);
            wave.tick(&mut ctx);
            active += wave.active_objects();
            active_decls.push(wave.declaration());
        }
        if show_snow {
            snow.tick(&mut ctx);
            active += snow.active_objects();
            dormant += snow.dormant_objects();
            active_decls.push(snow.declaration());
        }
        if show_dolphin {
            dolphin.tick(&mut ctx);
            active += dolphin.active_objects();
            active_decls.push(dolphin.declaration());
        }
        if show_ball {
            snowball.tick(&mut ctx);
            active += snowball.active_objects();
            active_decls.push(snowball.declaration());
        }
        if show_disint {
            disint.tick(&mut ctx);
            active += disint.active_objects();
            active_decls.push(disint.declaration());
        }
    }
    (active, dormant)
}

fn run_interactive() -> io::Result<()> {
    #[cfg(unix)]
    let _guard = RawTermGuard::enter();
    let (rows, cols) = term_size();
    let content_rows = rows.saturating_sub(1).max(1);
    let (surf_w, active_h) = (cols * 2, content_rows * 4);
    let full_h = rows * 4;

    let mut use_braille = true;
    let mut preset = DisruptionPreset::BackgroundOnly;
    let mut contrast_on = true;
    let mut wave_mode: Option<WaveMode> = None;
    let mut mode: u8 = 0;

    let mut vt = VtGrid::new(rows, cols);
    populate_demo_vt(&mut vt);
    let mut parser = VtParser::new();
    let mut mouse_parser = SgrMouseParser::new();

    let mut world = SimWorld::new(surf_w, full_h, 2026);
    let mut stack = LayerStack::new(surf_w, full_h);
    let l_wave = stack.add_layer("wave");
    let l_snow = stack.add_layer("snow-scene");
    let l_dolphin = stack.add_layer("dolphin");
    let l_ball = stack.add_layer("snowball");
    let l_disint = stack.add_layer("disintegrate");

    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let mut ov = VisualOverlay::default();

    let mut wave = WaveEffect::new();
    let mut snow = SnowSceneEffect::new(surf_w, active_h, 2026);
    snow.prewarm_seconds(45.0);
    snow.spawn_demo_snowman(0.72);
    let mut dolphin = DolphinEffect::new(surf_w, active_h);
    let mut snowball = SnowballEffect::new(surf_w, active_h);
    let mut disint = DisintegrateEffect::new(8);

    let mut out = io::stdout();
    let start = Instant::now();
    let mut clock = SceneClock::default();
    let mut next_paint = 32u64;
    let mut sim_total = 0u64;
    let mut last_active = 0usize;
    let mut last_dormant = 0usize;
    let mut active_decls = Vec::with_capacity(5);
    let mut last_hud_ms = 0u64;
    let mut last_hud_text = String::new();
    let mut last_pipeline = (0u64, 0u64, 0u64, 0u64, 0usize, 0usize);

    loop {
        let now_ms = start.elapsed().as_millis() as u64;
        // Sleep until the 32 ms render boundary so quiet-pointer wakes halve syscall overhead
        // while catching up exact 16 ms physics boundaries back-to-back before painting.
        let timeout_ms = next_paint.saturating_sub(now_ms) as i32;
        #[cfg(not(unix))]
        {
            let _ = timeout_ms;
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "interactive demo requires unix event-driven poll",
            ));
        }
        #[cfg(unix)]
        {
            let mut pfd = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
            let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if rc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                let mut raw = Vec::with_capacity(512);
                let mut buf = [0u8; 512];
                loop {
                    let n = io::stdin().read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if n < buf.len() {
                        break;
                    }
                    let mut p0 = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
                    if unsafe { libc::poll(&mut p0, 1, 0) } <= 0 {
                        break;
                    }
                }
                let ev_ms = start.elapsed().as_millis() as u64;
                let pre_ticks = clock.advance(ev_ms);
                if !pre_ticks.is_empty() {
                    let active_wave = if mode == 5 { Some(WaveMode::White) } else { wave_mode };
                    let t0 = Instant::now();
                    let (a, d) = step_effects(
                        pre_ticks, &mut world, &mut ov, &mut wave, &mut snow, &mut dolphin,
                        &mut snowball, &mut disint, active_wave, mode == 0 || mode == 1,
                        mode == 0 || mode == 2, mode == 0 || mode == 3, mode == 4, &mut active_decls,
                    );
                    sim_total += t0.elapsed().as_nanos() as u64;
                    last_active = a;
                    last_dormant = d;
                }
                let (mouse_evs, keys) = mouse_parser.feed(&raw);
                for mev in mouse_evs {
                    snow.handle_sgr_mouse(mev, surf_w, active_h, ev_ms, cols, content_rows);
                }
                for b in keys {
                    match b {
                        b'q' | b'Q' | 0x03 => return Ok(()),
                        b'1' => mode = 1,
                        b'2' => mode = 2,
                        b'3' => mode = 3,
                        b'4' => mode = 4,
                        b'5' => { mode = 5; wave.set_mode(WaveMode::White); }
                        b'a' | b'A' => mode = 0,
                        b'm' | b'M' => snow.throw_demo_snowball(),
                        b's' | b'S' => { snow.cycle_severity(); last_hud_ms = 0; }
                        b'w' | b'W' => {
                            wave_mode = match wave_mode {
                                None => { wave.set_phase(0.32); Some(WaveMode::White) }
                                Some(WaveMode::White) => Some(WaveMode::Gray),
                                Some(WaveMode::Gray) => None,
                            };
                            last_hud_ms = 0;
                        }
                        b'b' | b'B' => { use_braille = !use_braille; emitter.invalidate(); last_hud_ms = 0; }
                        b'c' | b'C' => { contrast_on = !contrast_on; last_hud_ms = 0; }
                        b'p' | b'P' => {
                            preset = match preset {
                                DisruptionPreset::BackgroundOnly => DisruptionPreset::VisualEffects,
                                DisruptionPreset::VisualEffects => DisruptionPreset::Unrestricted,
                                DisruptionPreset::Unrestricted => DisruptionPreset::BackgroundOnly,
                            };
                            last_hud_ms = 0;
                        }
                        _ => {}
                    }
                }
            } else {
                let _ = mouse_parser.flush_pending();
            }
        }

        let now_ms = start.elapsed().as_millis() as u64;
        let show_snow = mode == 0 || mode == 1;
        let show_dolphin = mode == 0 || mode == 2;
        let show_ball = mode == 0 || mode == 3;
        let show_disint = mode == 4;
        let active_wave = if mode == 5 { Some(WaveMode::White) } else { wave_mode };
        let show_wave = active_wave.is_some();

        let ticks = clock.advance(now_ms);
        if !ticks.is_empty() {
            let f0 = Instant::now();
            let (a, d) = step_effects(
                ticks, &mut world, &mut ov, &mut wave, &mut snow, &mut dolphin, &mut snowball,
                &mut disint, active_wave, show_snow, show_dolphin, show_ball, show_disint,
                &mut active_decls,
            );
            sim_total += f0.elapsed().as_nanos() as u64;
            last_active = a;
            last_dormant = d;
        }
        if clock.ms < next_paint {
            continue;
        }
        next_paint = (clock.ms / 32 + 1) * 32;

        stack.set_layer_enabled(l_wave, show_wave);
        stack.set_layer_enabled(l_snow, show_snow);
        stack.set_layer_enabled(l_dolphin, show_dolphin);
        stack.set_layer_enabled(l_ball, show_ball);
        stack.set_layer_enabled(l_disint, show_disint);

        let f1 = Instant::now();
        if show_wave { wave.rasterize(stack.layer_mut(l_wave), &mut ov, &vt); }
        if show_snow { snow.rasterize(stack.layer_mut(l_snow), &mut ov, &vt); }
        if show_dolphin { dolphin.rasterize(stack.layer_mut(l_dolphin), &mut ov, &vt); }
        if show_ball { snowball.rasterize(stack.layer_mut(l_ball), &mut ov, &vt); }
        if show_disint { disint.rasterize(stack.layer_mut(l_disint), &mut ov, &vt); }
        let composite = stack.compose_dirty();
        let f2 = Instant::now();

        let adapter: &dyn OutputAdapter = if use_braille { &BrailleAdapter } else { &HalfBlockAdapter };
        let decl = EffectDeclaration::union(active_decls.iter().copied());
        let cfg = EffectConfig {
            apply_contrast_mitigation: contrast_on,
            allow_visual_text_displacement: true,
            allow_visual_text_disintegration: true,
            ..Default::default()
        };
        let restrictions = UserRestrictions::from_preset(preset);

        if last_hud_text.is_empty() || now_ms.saturating_sub(last_hud_ms) >= 200 {
            last_hud_ms = now_ms;
            let wave_label = match active_wave {
                None => "off",
                Some(WaveMode::White) => "white",
                Some(WaveMode::Gray) => "gray",
            };
            let (s_ns, r_ns, c_ns, e_ns, ev, em) = last_pipeline;
            let hud_inner = format!(
                " {} | {} | w:{} | c:{} | {}us(s{} r{} c{} e{}) ev:{} em:{} obj:{}",
                adapter.name(),
                snow.severity.label(),
                wave_label,
                if contrast_on { "on" } else { "off" },
                (s_ns + r_ns + c_ns + e_ns) / 1000,
                s_ns / 1000,
                r_ns / 1000,
                c_ns / 1000,
                e_ns / 1000,
                ev,
                em,
                last_active
            );
            let max_hud = cols.saturating_sub(2);
            let clipped: String = hud_inner.chars().take(max_hud).collect();
            if clipped != last_hud_text {
                last_hud_text = clipped;
                let hud = format!(
                    "\x1b[{};1H\x1b[48;2;24;34;48m\x1b[38;2;215;226;240m{:<width$}\x1b[m",
                    rows,
                    last_hud_text,
                    width = max_hud
                );
                parser.feed(&mut vt, hud.as_bytes());
            }
        }

        let t_comp = Instant::now();
        let _ = comp.compose(&vt, composite, adapter, decl, cfg, restrictions, Some(&ov), false);
        let t_emit = Instant::now();
        let (ansi, emitted) = emitter.emit_dirty(comp.composed(), comp.dirty_cells(), None);
        vt.clear_dirty();
        let t_done = Instant::now();

        let sim_ns = std::mem::take(&mut sim_total);
        let rast_ns = (f2 - f1).as_nanos() as u64;
        let comp_ns = (t_emit - t_comp).as_nanos() as u64;
        let emit_ns = (t_done - t_emit).as_nanos() as u64;
        comp.telemetry.active_objects = last_active;
        comp.telemetry.dormant_objects = last_dormant;
        comp.telemetry.sim_time_ns = sim_ns;
        comp.telemetry.raster_time_ns = rast_ns;
        comp.telemetry.compose_time_ns = comp_ns;
        comp.telemetry.emit_time_ns = emit_ns;
        comp.telemetry.cpu_time_ns = sim_ns + rast_ns + comp_ns + emit_ns;
        comp.telemetry.pixels_changed = composite.damage.pixels_changed;
        comp.telemetry.cells_emitted = emitted;
        comp.telemetry.memory_bytes = stack.memory_bytes();
        last_pipeline = (sim_ns, rast_ns, comp_ns, emit_ns, comp.telemetry.cells_evaluated, emitted);

        if !ansi.is_empty() {
            out.write_all(ansi.as_bytes())?;
            out.flush()?;
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--self-test") {
        if let Err(e) = checks::run_self_test() {
            eprintln!("backmux-engine --self-test: FAIL: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--bench") {
        checks::run_bench();
        return;
    }
    if let Err(e) = run_interactive() {
        eprintln!("backmux-engine demo error: {e}");
        std::process::exit(1);
    }
}
