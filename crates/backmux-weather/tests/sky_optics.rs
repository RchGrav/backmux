//! Scenarios G and H. Exercise the exported weather controls and inspect
//! resolved retained cells, including the final frame after all light clears.
#[path = "support/motion.rs"]
mod motion;

use backmux_weather::{package, EffectControls, EnvironmentReport};
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_scene_api::{
    package::ControlValue, CellAttrs, CellRecord, ColorSpec, GlyphRef, OpticalMode, SemanticFlags,
    TintMode,
};
use motion::{lightness, Strip};

const W: usize = 64;
const H: usize = 20;
const TICK: u64 = 16_000_000;

fn terminal() -> Vec<CellRecord> {
    let charcoal = CellRecord {
        fg: ColorSpec::indexed(247, 158, 158, 158),
        bg: ColorSpec::indexed(237, 58, 58, 58),
        ..Default::default()
    };
    let mut cells = vec![charcoal; W * H];
    for (row, line) in [
        (
            1,
            "STATION 07     NORTH PIER      WEATHER OBSERVATIONS     14:05",
        ),
        (
            3,
            "Wind   WSW 18 kt     Visibility   10 mi       Air   21.3 C",
        ),
        (
            5,
            "Buoy   16.4 C        Swell        1.7 m       Tide  rising",
        ),
        (17, "Last observation synced"),
    ] {
        for (col, ch) in line.chars().enumerate() {
            let cell = &mut cells[row * W + 2 + col];
            if row == 3 {
                cell.fg = ColorSpec::truecolor(198, 219, 234);
                cell.bg = ColorSpec::truecolor(36, 53, 63);
                cell.attrs = CellAttrs(CellAttrs::BOLD);
            }
            if ch != ' ' {
                cell.glyph = GlyphRef::Scalar(ch);
                cell.semantic = SemanticFlags(SemanticFlags::TEXT_GLYPH);
            }
        }
    }
    cells
}

fn publish(world: &mut EngineWorld, strip: &mut Strip, cells: &[CellRecord]) {
    let seeds: Vec<_> = cells
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let GlyphRef::Scalar(ch) = c.glyph else {
                return None;
            };
            Some(SourceGlyphSeed::from_char(
                1,
                1,
                (i / W) as u16,
                (i % W) as u16,
                ch,
                c.fg.rgb,
                true,
            ))
        })
        .collect();
    world.sync_source_glyphs(W as u16, H as u16, &seeds);
    strip.cells(cells);
}

fn setup(name: &str) -> (EngineWorld, Strip, Vec<CellRecord>) {
    let mut world = EngineWorld::new(Default::default());
    let mut strip = Strip::new(name);
    let source = terminal();
    publish(&mut world, &mut strip, &source);
    let report = EnvironmentReport {
        daylight: 1.,
        sunlight_override: Some(1.),
        upper_wind_x: Some(1.5),
        ambient_c: 21.3,
        precip_rate_scale: 0.,
        inhabitants: false,
        ..Default::default()
    };
    world.install_package(&package(&report)).unwrap();
    assert_eq!(world.environment_stock().active_lightning_segments, 0);
    exact(&source, &strip.sample(&mut world, "clear"));
    (world, strip, source)
}

fn exact(source: &[CellRecord], frame: &[CellRecord]) {
    assert_eq!(source.len(), frame.len());
    for (i, (src, out)) in source.iter().zip(frame).enumerate() {
        assert_eq!(src, out, "native VT mismatch at {}, {}", i / W, i % W);
    }
}

// Measure the signed optical change of both channels at each text cell.
// Blank cells may legitimately show the lightning bolt itself.
fn deltas(source: &[CellRecord], frame: &[CellRecord], minimum: &mut f64) -> Vec<(f64, f64)> {
    assert_eq!(source.len(), frame.len());
    source
        .iter()
        .zip(frame)
        .filter_map(|(src, out)| {
            if src.glyph == GlyphRef::Blank {
                return None;
            }
            assert_eq!(
                (src.glyph, src.width, src.attrs, src.link_id),
                (out.glyph, out.width, out.attrs, out.link_id)
            );
            let fg = lightness(out.fg.rgb);
            let bg = lightness(out.bg.rgb);
            *minimum = minimum.min(fg - bg);
            Some((fg - lightness(src.fg.rgb), bg - lightness(src.bg.rgb)))
        })
        .collect()
}

#[test]
fn storm_layers_reach_the_same_cells_as_ordered_shadow_and_glow_samples() {
    let (mut world, _, _) = setup("sky-overlap");
    world
        .set_control("cloud_cover", ControlValue::Scalar(0.8))
        .unwrap();
    world.trigger_control("lightning").unwrap();
    world.step_ns(8 * TICK);
    let mut layers = Vec::new();
    world.collect_cell_bg_tints(&mut layers);
    assert!(layers.windows(2).any(|pair| {
        let [a, b] = [pair[0], pair[1]];
        let (Some(shadow), Some(glow)) = (a.optics, b.optics) else {
            return false;
        };
        a.row == b.row
            && a.col == b.col
            && a.alpha > 0
            && b.alpha > 0
            && shadow.mode == TintMode::Simultaneous
            && glow.mode == TintMode::Simultaneous
            && shadow.optical == OpticalMode::Attenuation
            && glow.optical == OpticalMode::Illumination
    }));
}

#[test]
fn drifting_cloud_schedules_its_own_motion() {
    let (mut world, _, _) = setup("sky-idle");
    // Allow the initial viewport/source publication to become quiescent.
    world.step_ns(120 * TICK);
    assert_eq!(world.next_deadline_ns(), None);
    world
        .set_control("cloud_cover", ControlValue::Scalar(0.8))
        .unwrap();
    assert!(
        world.next_deadline_ns().is_some(),
        "an advected cloud needs frames even in dry, empty skies"
    );
    world
        .set_control("cloud_cover", ControlValue::Scalar(0.))
        .unwrap();
    world.step_ns(TICK);
    assert!(
        world.next_deadline_ns().is_none(),
        "clear sky should return to idle"
    );
}

#[test]
fn passing_cloud_cools_and_dims_native_text_then_sunlight_returns() {
    let (mut world, mut strip, source) = setup("sky-cloud");
    world
        .set_control("cloud_cover", ControlValue::Scalar(0.8))
        .unwrap();
    // Hold the driver constant. Only the simulated upper wind can move a
    // shadow across the station. Check the same glyph before and after.
    let mut minimum = 1.;
    let mut trace = Vec::new();
    let mut cool = false;
    for sample in 0..25 {
        world.step_ns(32 * TICK);
        let label = match sample {
            0 => "cloud",
            4 => "wind",
            8 => "drift",
            12 => "shadow",
            16 => "pass",
            20 => "trailing edge",
            24 => "sun breaks",
            _ => "",
        };
        let frame = strip.sample(&mut world, label);
        let delta = deltas(&source, &frame, &mut minimum);
        for (src, out) in source.iter().zip(&frame) {
            if src.glyph == GlyphRef::Blank || src.fg.rgb[0] != src.fg.rgb[2] {
                continue;
            }
            cool |= out.fg.rgb[2] > out.fg.rgb[0]
                && lightness(out.fg.rgb) < lightness(src.fg.rgb)
                && lightness(out.bg.rgb) < lightness(src.bg.rgb);
        }
        trace.push(delta);
    }
    world
        .set_control("cloud_cover", ControlValue::Scalar(0.))
        .unwrap();
    world.step_ns(TICK);
    exact(&source, &strip.sample(&mut world, "sunlight"));
    // Neighboring parts of the cloud field must brighten and dim at
    // the same time. A uniform animation of the whole screen fails here.
    let advection = trace.windows(2).any(|pair| {
        let mut lighter = false;
        let mut darker = false;
        for (&(f0, b0), &(f1, b1)) in pair[0].iter().zip(&pair[1]) {
            lighter |= f1 > f0 && b1 > b0;
            darker |= f1 < f0 && b1 < b0;
        }
        lighter && darker
    });
    let mut moving = 0;
    let mut fg = 0.;
    let mut bg = 0.;
    for i in 0..trace[0].len() {
        let (start_f, start_b) = trace[0][i];
        let (end_f, end_b) = trace.last().unwrap()[i];
        let mut shadow = false;
        for sample in &trace {
            let (f, b) = sample[i];
            fg = f64::min(fg, f);
            bg = f64::min(bg, b);
            if f < 0. && b < 0. && f < start_f.min(end_f) && b < start_b.min(end_b) {
                shadow = true;
            }
        }
        moving += usize::from(shadow);
    }
    eprintln!("G cloud, minimum foreground/background shifts {fg:.5}/{bg:.5}, moving shadows {moving}, cool tint {cool}");
    strip.finish();
    assert!(minimum >= 0.18, "signed contrast {minimum}");
    assert!(
        moving > 0,
        "no glyph darkened under a moving cloud and then recovered"
    );
    assert!(advection, "the cloud field must move across the station");
    assert!(
        trace.windows(3).any(|t| {
            (0..t[0].len()).any(|i| {
                let (a, b, c) = (t[0][i], t[1][i], t[2][i]);
                a.0 > b.0 && b.0 > c.0 && a.1 > b.1 && b.1 > c.1
            })
        }),
        "a shadow must deepen gradually on both channels"
    );
    assert!(cool, "the cloud must cast a cool shadow on neutral text");
}

#[test]
fn lightning_brightens_both_channels_preserves_contrast_and_releases_the_latest_vt() {
    let (mut world, mut strip, mut source) = setup("sky-lightning");
    world.trigger_control("lightning").unwrap();
    assert!(world.environment_stock().active_lightning_segments > 0);
    let mut minimum = 1.;
    let mut peaks = Vec::new();
    let mut direct_light = false;
    for tick in 1..=60 {
        world.step_ns(TICK);
        let label = match tick {
            1 => "leader",
            5 => "flicker",
            8 => "strike",
            14 => "corona",
            22 => "decay",
            30 => "afterglow",
            60 => "clear",
            _ => "",
        };
        if tick == 14 {
            // A concurrent terminal edit must survive the flash and its fade.
            let index = W + 2 + "STATION 0".len();
            source[index].glyph = GlyphRef::Scalar('8');
            source[index].attrs = CellAttrs(CellAttrs::UNDERLINE);
            publish(&mut world, &mut strip, &source);
        }
        let frame = strip.sample(&mut world, label);
        let delta = deltas(&source, &frame, &mut minimum);
        let peak = delta.iter().map(|&(f, b)| f.min(b)).fold(0., f64::max);
        peaks.push(peak);
        if tick == 8 {
            // A contrast repair can also lift text. Require illumination
            // where the native foreground was already bright enough.
            direct_light = source.iter().zip(&frame).any(|(src, out)| {
                src.glyph != GlyphRef::Blank
                    && lightness(src.fg.rgb) - lightness(out.bg.rgb) > 0.2
                    && lightness(out.fg.rgb) > lightness(src.fg.rgb)
                    && lightness(out.bg.rgb) > lightness(src.bg.rgb)
            });
            eprintln!(
                "H strike, maximum fg/bg shifts {:.5}/{:.5}, simultaneous {peak:.5}, direct light {direct_light}",
                delta.iter().map(|d| d.0).fold(0., f64::max),
                delta.iter().map(|d| d.1).fold(0., f64::max)
            );
        }
        if tick == 60 {
            exact(&source, &frame);
        }
    }
    strip.finish();
    assert!(minimum >= 0.18, "signed contrast {minimum}");
    assert!(
        peaks[7] > 0.,
        "the strike must illuminate foreground and background together"
    );
    assert!(
        peaks[7] > peaks[4] && peaks[7] > peaks[29],
        "missing pulse or fade"
    );
    assert!(direct_light, "light did not reach high-contrast text");
    assert_eq!(peaks[59], 0.);
}
