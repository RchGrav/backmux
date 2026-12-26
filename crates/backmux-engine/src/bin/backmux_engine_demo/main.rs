//! Standalone interactive tech-demo & benchmark binary for `backmux-engine`.
//!
//! Uses a 7-layer `LayerStack`, SGR any-event mouse tracking (`?1003h`/`?1006h`),
//! `SIGWINCH` self-pipe live resize with synchronized `?2026h` redraw, fixed
//! monotonic `16 ms` physics steps scaled by `1/16x..8x` speed controls,
//! separate `32 ms` render cadence, secondary-only grab/throw, and active-only
//! `EffectDeclaration::union`.
mod checks;
mod scene;
mod term;

use backmux_engine::adapter::{AnsiEmitter, BrailleAdapter, HalfBlockAdapter, OutputAdapter};
use backmux_engine::compositor::{
    Compositor, DisruptionPreset, EffectConfig, EffectDeclaration, UserRestrictions, VisualOverlay,
};
use backmux_engine::effects::{
    DisintegrateEffect, DolphinEffect, GalaxyEffect, GravityEffect, SnowballEffect, WaveEffect,
    WaveMode,
};
use backmux_engine::sim::SimWorld;
use backmux_engine::snow_scene::{SgrMouseParser, SnowSceneEffect};
use backmux_engine::vt::{VtGrid, VtParser};
use scene::{build_stack, mode_flags, mode_label, Effects};
use std::io::{self, Read, Write};
use std::time::Instant;
#[cfg(unix)]
use term::{RawTermGuard, WinchPipe};
use term::term_size;

const SPEEDS: [f32; 8] = [0.0625, 0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0];
const DEFAULT_SPEED_IDX: usize = 4;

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
        b"  [1] Snow  [2] Dolphin  [3] Snowball  [4] Disint  [5] Gravity  [6] Galaxy  [7] Wave  [a] All",
        b"  [-/=] Speed  [0] 1x  [Space] Pause  [.] Step  [s] Storm  [</>] Wind  [m] Ball  [w] Wave  [b/c/p/q]",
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
    #[allow(dead_code)]
    fn advance(&mut self, now: u64) -> std::ops::RangeInclusive<u64> {
        let first = self.ms / 16 + 1;
        self.ms = now / 16 * 16;
        first..=self.ms / 16
    }
}

struct SpeedClock {
    last_now_ms: u64,
    sim_acc_ms: f64,
    sim_tick: u64,
}

impl SpeedClock {
    fn new(now_ms: u64) -> Self {
        Self { last_now_ms: now_ms, sim_acc_ms: 0.0, sim_tick: 0 }
    }

    fn advance(&mut self, now_ms: u64, speed: f32, paused: bool) -> usize {
        let delta = now_ms.saturating_sub(self.last_now_ms) as f64;
        self.last_now_ms = now_ms;
        if paused || speed <= 0.0 {
            return 0;
        }
        self.sim_acc_ms = (self.sim_acc_ms + delta * speed as f64).min(256.0);
        let ticks = (self.sim_acc_ms / 16.0).floor() as usize;
        self.sim_acc_ms -= (ticks as f64) * 16.0;
        ticks
    }

    fn next_tick_ms(&mut self) -> u64 {
        self.sim_tick += 1;
        self.sim_tick * 16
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

#[test]
fn speed_clock_scales_and_pauses_cleanly() {
    let mut sc = SpeedClock::new(0);
    assert_eq!(sc.advance(16, 1.0, false), 1);
    assert_eq!(sc.advance(48, 0.5, false), 1);
    assert_eq!(sc.advance(148, 4.0, true), 0);
    assert_eq!(sc.advance(164, 4.0, false), 4);
}

fn run_interactive() -> io::Result<()> {
    #[cfg(unix)]
    let _guard = RawTermGuard::enter();
    #[cfg(unix)]
    let winch = WinchPipe::install();

    let (mut rows, mut cols) = term_size();
    let mut content_rows = rows.saturating_sub(1).max(1);
    let (mut surf_w, mut active_h) = (cols * 2, content_rows * 4);
    let mut full_h = rows * 4;

    let mut use_braille = true;
    let mut preset = DisruptionPreset::BackgroundOnly;
    let mut contrast_on = true;
    let mut wave_mode: Option<WaveMode> = None;
    let mut mode: u8 = 0;
    let mut speed_idx: usize = DEFAULT_SPEED_IDX;
    let mut paused = false;
    let mut step_once = false;
    let mut need_sync_redraw = false;

    let mut vt = VtGrid::new(rows, cols);
    populate_demo_vt(&mut vt);
    let mut parser = VtParser::new();
    let mut mouse_parser = SgrMouseParser::new();

    let mut world = SimWorld::new(surf_w, full_h, 2026);
    let (mut stack, mut ids) = build_stack(surf_w, full_h);
    let mut comp = Compositor::new(rows, cols);
    let mut emitter = AnsiEmitter::new(rows, cols);
    let mut ov = VisualOverlay::default();

    let mut snow = SnowSceneEffect::new(surf_w, active_h, 2026);
    snow.ledges.sync_vt(&vt, surf_w, active_h);
    snow.ledges.prewarm(1.6);
    snow.prewarm_seconds(45.0);
    snow.spawn_demo_snowman(0.72);
    let mut fx = Effects {
        wave: WaveEffect::new(),
        snow,
        dolphin: DolphinEffect::new(surf_w, active_h),
        ball: SnowballEffect::new(surf_w, active_h),
        disint: DisintegrateEffect::new(2),
        gravity: GravityEffect::new(),
        galaxy: GalaxyEffect::new(),
    };

    let mut out = io::stdout();
    let start = Instant::now();
    let mut clock = SpeedClock::new(0);
    let mut next_paint = 32u64;
    let mut sim_total = 0u64;
    let mut last_active = 0usize;
    let mut last_dormant = 0usize;
    let mut active_decls = Vec::with_capacity(7);
    let mut last_hud_ms = 0u64;
    let mut last_hud_text = String::new();
    let mut last_pipeline = (0u64, 0u64, 0u64, 0u64, 0usize, 0usize);

    loop {
        let now_ms = start.elapsed().as_millis() as u64;
        let timeout_ms = next_paint.saturating_sub(now_ms).min(200) as i32;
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
            let winch_fd = winch.as_ref().map_or(-1, |w| w.read_fd);
            let mut pfds = [
                libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: winch_fd, events: libc::POLLIN, revents: 0 },
            ];
            let nfds = if winch_fd >= 0 { 2 } else { 1 };
            let rc = unsafe { libc::poll(pfds.as_mut_ptr(), nfds, timeout_ms) };
            if rc > 0 && winch_fd >= 0 && (pfds[1].revents & libc::POLLIN) != 0 {
                if let Some(w) = &winch {
                    w.drain();
                }
                let (nr, nc) = term_size();
                if nr != rows || nc != cols {
                    rows = nr;
                    cols = nc;
                    content_rows = rows.saturating_sub(1).max(1);
                    surf_w = cols * 2;
                    active_h = content_rows * 4;
                    full_h = rows * 4;
                    vt = VtGrid::new(rows, cols);
                    populate_demo_vt(&mut vt);
                    world = SimWorld::new(surf_w, full_h, 2026);
                    let built = build_stack(surf_w, full_h);
                    stack = built.0;
                    ids = built.1;
                    comp = Compositor::new(rows, cols);
                    emitter = AnsiEmitter::new(rows, cols);
                    fx.snow.resize(surf_w, active_h);
                    fx.dolphin.resize(surf_w, active_h);
                    fx.ball = SnowballEffect::new(surf_w, active_h);
                    fx.disint.invalidate();
                    fx.gravity.invalidate();
                    fx.galaxy.invalidate();
                    last_hud_text.clear();
                    last_hud_ms = 0;
                    need_sync_redraw = true;
                }
            }
            if rc > 0 && (pfds[0].revents & libc::POLLIN) != 0 {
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
                let pre = clock.advance(ev_ms, SPEEDS[speed_idx], paused);
                if pre > 0 {
                    let (aw, flags) = mode_flags(mode, wave_mode);
                    let t0 = Instant::now();
                    let (a, d) = fx.step_ticks(pre, &mut || clock.next_tick_ms(), &mut world, aw, flags);
                    sim_total += t0.elapsed().as_nanos() as u64;
                    last_active = a;
                    last_dormant = d;
                }
                let (mouse_evs, keys) = mouse_parser.feed(&raw);
                for mev in mouse_evs {
                    fx.snow.handle_sgr_mouse(mev, surf_w, active_h, ev_ms, cols, content_rows);
                }
                for b in keys {
                    match b {
                        b'q' | b'Q' | 0x03 => return Ok(()),
                        b'1' => { mode = 1; last_hud_ms = 0; }
                        b'2' => { mode = 2; last_hud_ms = 0; }
                        b'3' => { mode = 3; last_hud_ms = 0; }
                        b'4' => {
                            mode = 4;
                            fx.disint.invalidate();
                            if preset == DisruptionPreset::BackgroundOnly {
                                preset = DisruptionPreset::VisualEffects;
                            }
                            last_hud_ms = 0;
                        }
                        b'5' => {
                            mode = 5;
                            fx.gravity.invalidate();
                            if preset == DisruptionPreset::BackgroundOnly {
                                preset = DisruptionPreset::VisualEffects;
                            }
                            last_hud_ms = 0;
                        }
                        b'6' => {
                            mode = 6;
                            fx.galaxy.invalidate();
                            if preset == DisruptionPreset::BackgroundOnly {
                                preset = DisruptionPreset::VisualEffects;
                            }
                            last_hud_ms = 0;
                        }
                        b'7' => { mode = 7; fx.wave.set_mode(WaveMode::White); fx.wave.set_phase(0.32); last_hud_ms = 0; }
                        b'a' | b'A' => { mode = 0; last_hud_ms = 0; }
                        b'[' | b'-' => { speed_idx = speed_idx.saturating_sub(1); last_hud_ms = 0; }
                        b']' | b'=' | b'+' => { speed_idx = (speed_idx + 1).min(SPEEDS.len() - 1); last_hud_ms = 0; }
                        b'0' => { speed_idx = DEFAULT_SPEED_IDX; paused = false; last_hud_ms = 0; }
                        b' ' => { paused = !paused; last_hud_ms = 0; }
                        b'.' => { if paused { step_once = true; last_hud_ms = 0; } }
                        b'<' | b',' => { fx.snow.set_wind(fx.snow.signed_wind - 0.2); last_hud_ms = 0; }
                        b'>' => { fx.snow.set_wind(fx.snow.signed_wind + 0.2); last_hud_ms = 0; }
                        b'm' | b'M' => fx.snow.throw_demo_snowball(),
                        b's' | b'S' => { fx.snow.cycle_severity(); last_hud_ms = 0; }
                        b'w' | b'W' => {
                            wave_mode = match wave_mode {
                                None => { fx.wave.set_phase(0.32); Some(WaveMode::White) }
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
            } else if rc == 0 {
                let _ = mouse_parser.flush_pending();
            }
        }

        let now_ms = start.elapsed().as_millis() as u64;
        let (active_wave, flags) = mode_flags(mode, wave_mode);
        let mut ticks = clock.advance(now_ms, SPEEDS[speed_idx], paused);
        if step_once {
            ticks = 1;
            step_once = false;
        }
        if ticks > 0 {
            let f0 = Instant::now();
            let (a, d) = fx.step_ticks(ticks, &mut || clock.next_tick_ms(), &mut world, active_wave, flags);
            sim_total += f0.elapsed().as_nanos() as u64;
            last_active = a;
            last_dormant = d;
        }
        if !need_sync_redraw && last_hud_ms != 0 && now_ms < next_paint {
            continue;
        }
        next_paint = (now_ms / 32 + 1) * 32;

        let f1 = Instant::now();
        fx.rasterize_active(&mut stack, &ids, &mut ov, &vt, active_wave, flags, &mut active_decls);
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

        if last_hud_text.is_empty() || now_ms.saturating_sub(last_hud_ms) >= 180 {
            last_hud_ms = now_ms;
            let sp_lbl = if paused { "PAUSED".to_string() } else { format!("{:.2}x", SPEEDS[speed_idx]) };
            let p_lbl = match preset {
                DisruptionPreset::BackgroundOnly => "bg",
                DisruptionPreset::VisualEffects => "vis",
                DisruptionPreset::Unrestricted => "all",
            };
            let (s_ns, r_ns, c_ns, e_ns, ev, em) = last_pipeline;
            let hud_inner = format!(
                " {} | {} | p:{} | {} | w:{:+.1} | {} | c:{} | {}us(s{} r{} c{} e{}) ev:{} em:{} obj:{}",
                mode_label(mode),
                sp_lbl,
                p_lbl,
                fx.snow.severity.label(),
                fx.snow.signed_wind,
                adapter.name(),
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
        let _ = comp.compose(&vt, composite, adapter, decl, cfg, restrictions, Some(&ov), need_sync_redraw);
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

        if need_sync_redraw {
            out.write_all(b"\x1b[?2026h\x1b[2J")?;
            out.write_all(ansi.as_bytes())?;
            out.write_all(b"\x1b[?2026l")?;
            out.flush()?;
            need_sync_redraw = false;
        } else if !ansi.is_empty() {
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
