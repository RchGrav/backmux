//! C–F: rise and recession behind application-authored colors.
#[path = "support/motion.rs"]
mod motion;
use backmux_weather::{package, EnvironmentReport};
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_scene_api::{
    matter::MatterScene, package::ControlValue, CellAttrs, CellRecord, ColorSpec, GlyphRef,
    OpticalMode, SemanticFlags, TintMode,
};

const STEP: u64 = 16_000_000;
const COLS: usize = 52;
const ROWS: usize = 15;
const WHITE: ColorSpec = ColorSpec::truecolor(255, 255, 255);
const BLACK: ColorSpec = ColorSpec::truecolor(0, 0, 0);
const GREEN: ColorSpec = ColorSpec::truecolor(13, 170, 68);
const GREEN_AT: usize = 10 * COLS + 4;

fn native() -> Vec<CellRecord> {
    let mut cells = vec![CellRecord::default(); COLS * ROWS];
    let mut write = |row: usize, col: usize, label: &str, fg, bg, attr| {
        for (x, ch) in label.chars().enumerate() {
            let mut semantic = SemanticFlags::TEXT_GLYPH;
            if bg == BLACK {
                semantic |= SemanticFlags::EXPLICIT_BLACK_BG;
            }
            cells[row * COLS + col + x] = CellRecord {
                glyph: GlyphRef::Scalar(ch),
                semantic: SemanticFlags(semantic),
                attrs: CellAttrs(attr),
                fg,
                bg,
                ..Default::default()
            };
        }
    };
    let plain = CellRecord::default();
    write(10, 4, "Green", WHITE, GREEN, 0);
    write(10, 21, "Ordinary", plain.fg, plain.bg, 0);
    write(
        10,
        39,
        "Yellow",
        WHITE,
        ColorSpec::truecolor(232, 201, 24),
        0,
    );
    write(8, 4, "Blue", WHITE, ColorSpec::truecolor(20, 80, 211), 0);
    write(8, 21, "Reverse", GREEN, WHITE, CellAttrs::REVERSE);
    write(
        8,
        39,
        "DarkRed",
        ColorSpec::truecolor(133, 24, 29),
        ColorSpec::truecolor(255, 182, 186),
        0,
    );
    write(
        12,
        4,
        "Palette",
        ColorSpec::indexed(15, 255, 255, 255),
        ColorSpec::indexed(236, 48, 48, 48),
        0,
    );
    write(12, 21, "BlackBG", WHITE, BLACK, 0);
    write(
        12,
        39,
        "BlackInk",
        BLACK,
        ColorSpec::truecolor(255, 245, 156),
        0,
    );
    cells
}

fn visual(c: CellRecord) -> ([u8; 3], [u8; 3]) {
    if c.attrs.contains(CellAttrs::REVERSE) {
        (c.bg.rgb, c.fg.rgb)
    } else {
        (c.fg.rgb, c.bg.rgb)
    }
}

fn sync(w: &mut EngineWorld, cells: &[CellRecord]) {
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
                (i / COLS) as u16,
                (i % COLS) as u16,
                ch,
                visual(*c).0,
                true,
            ))
        })
        .collect();
    w.sync_source_glyphs(COLS as u16, ROWS as u16, &seeds);
}

fn basin(source: &[CellRecord]) -> EngineWorld {
    let mut w = EngineWorld::new(Default::default());
    sync(&mut w, source);
    let report = EnvironmentReport {
        rain_flux: 1.,
        precip_rate_scale: 5.,
        ambient_c: 12.,
        humidity: 1.,
        drainage: 2,
        inhabitants: false,
        ..Default::default()
    };
    w.install_package(&package(&report)).unwrap();
    w
}

fn glyphs(source: &[CellRecord], frame: &[CellRecord]) {
    for (i, (native, visible)) in source.iter().zip(frame).enumerate() {
        if native.glyph != GlyphRef::Blank {
            assert_eq!(visible.glyph, native.glyph, "changed character at {i}");
            assert_eq!(visible.width, native.width);
        }
    }
}

fn exact(source: &[CellRecord], frame: &[CellRecord]) {
    assert_eq!(frame.len(), source.len());
    for (i, (native, visible)) in source.iter().zip(frame).enumerate() {
        assert_eq!(native, visible, "dry cell {i}");
    }
}

fn submerged(source: &[CellRecord], frame: &[CellRecord]) {
    let pair = |row: usize, col: usize| visual(frame[row * COLS + col]);
    for row in [8, 10, 12] {
        for col in [4, 21, 39] {
            eprintln!("wet {row},{col}: {:?}", pair(row, col));
        }
    }
    for (i, (native, visible)) in source.iter().zip(frame).enumerate() {
        if native.glyph == GlyphRef::Blank {
            continue;
        }
        let (ink, paper) = visual(*visible);
        let (original, base) = visual(*native);
        assert_ne!(paper, base, "no transmitted color at {i}");
        let delta = motion::lightness(ink) - motion::lightness(paper);
        if original == BLACK.rgb && ink == BLACK.rgb {
            assert!(-delta >= 0.18, "pure black on {paper:?}");
        } else {
            assert!(
                delta >= 0.18,
                "{i}: {ink:?} on {paper:?}, signed ΔL={delta}"
            );
        }
        if original == WHITE.rgb || original == CellRecord::default().fg.rgb {
            assert_ne!(ink, original, "no immersion at {i}");
            assert!(
                ink[2] > ink[0] && ink[1] > ink[0],
                "{i}: expected light blue, saw {ink:?}"
            );
        }
    }
    let ordinary = pair(10, 21).1;
    let green = pair(10, 4).1;
    let yellow = pair(10, 39).1;
    let blue = pair(8, 4).1;
    let reverse = pair(8, 21).1;
    assert!(green[1] > ordinary[1] && green[2] > GREEN.rgb[2]);
    assert!(yellow[0] > green[0] && yellow[1] > ordinary[1] && yellow[2] > 24);
    assert!(blue[2] > blue[1] && blue[2] > blue[0] && blue != ordinary);
    assert!(reverse[1] > blue[1] && reverse[2] > GREEN.rgb[2]);
}

#[test]
fn native_highlights_under_rising_and_receding_water() {
    let original = native();
    let mut source = original.clone();
    let mut w = basin(&source);
    let mut strip = motion::Strip::new("vt-immersion");
    strip.cells(&source);
    exact(&source, &strip.sample(&mut w, "Native VT"));
    let mut tints = Vec::new();
    let mut last = None;
    let mut first = None;
    let mut intermediate = None;
    let mut started = false;
    for _ in 0..1200 {
        w.step_ns(STEP);
        if !started && w.stock().volume > 180. {
            strip.frame(&mut w, "Pool forming");
            started = true;
        }
        // Sample each change at the waterline until both optical stages
        // have appeared. No dependency on an internal alpha cap or clock.
        if intermediate.is_none() {
            w.collect_cell_bg_tints(&mut tints);
            let material = tints
                .iter()
                .find(|t| usize::from(t.row) * COLS + usize::from(t.col) == GREEN_AT)
                .map(|t| (t.alpha, t.rgb));
            if material.is_some() && material != last {
                let caption = if first.is_none() { "First contact" } else { "" };
                let frame = strip.sample(&mut w, caption);
                glyphs(&source, &frame);
                let (ink, paper) = visual(frame[GREEN_AT]);
                if first.is_none() {
                    first = Some((ink, paper));
                } else if ink[2] > ink[0] {
                    intermediate = Some(ink);
                    strip.frame(&mut w, "Ink taking color");
                }
            }
            last = material;
        }
        if w.stock().volume >= 1250. {
            break;
        }
    }
    w.set_control("rain", ControlValue::Scalar(0.)).unwrap();
    w.set_control("rate", ControlValue::Scalar(0.)).unwrap();
    for _ in 0..210 {
        w.step_ns(STEP);
    }
    assert_eq!(w.stock().liquid_count, 0);
    assert!(w.stock().volume >= 1250.);
    w.collect_cell_bg_tints(&mut tints);
    let water = tints
        .iter()
        .find(|t| usize::from(t.row) * COLS + usize::from(t.col) == GREEN_AT)
        .unwrap();
    let tag = water.optics.unwrap();
    assert_eq!(water.alpha, 255);
    assert_eq!(tag.optical, OpticalMode::Transmission);
    assert_eq!(tag.mode, TintMode::BackgroundThenChar);
    let wet = strip.sample(&mut w, "Fully submerged");
    glyphs(&source, &wet);
    let (ink, paper) = visual(wet[GREEN_AT]);
    eprintln!("Green VT: contact {first:?}, intermediate ink {intermediate:?}, submerged {ink:?}/{paper:?}");
    for (x, c) in "Modified".chars().enumerate() {
        source[10 * COLS + 21 + x].glyph = GlyphRef::Scalar(c);
    }
    sync(&mut w, &source);
    strip.cells(&source);
    w.step_ns(STEP);
    glyphs(&source, &strip.sample(&mut w, "Edit underwater"));
    w.set_control("drain_open", ControlValue::Bool(true))
        .unwrap();
    let mut stages = [(950., "Drain open"), (475., "Receding"), (125., "Shallows")]
        .into_iter()
        .peekable();
    for _ in 0..1800 {
        w.step_ns(STEP);
        if let Some(&(level, label)) = stages.peek() {
            if w.stock().volume < level {
                glyphs(&source, &strip.sample(&mut w, label));
                stages.next();
            }
        }
        if w.stock().volume < 0.01 {
            break;
        }
    }
    assert!(stages.next().is_none());
    assert!(w.stock().volume < 0.01 && w.ledger().verify_closure());
    w.collect_cell_bg_tints(&mut tints);
    assert!(tints.is_empty());
    exact(&source, &strip.sample(&mut w, "Current VT restored"));
    strip.finish();
    submerged(&original, &wet);
    let (white, tinted) = first.expect("rising water reached the green highlight");
    assert_eq!(white, WHITE.rgb, "water must reach the background first");
    assert_ne!(tinted, GREEN.rgb);
    assert!(tinted[2] > GREEN.rgb[2]);
    let mid = intermediate.expect("rising water also tints white text");
    // Blue cast is measured in the actual 8-bit endpoint colors. The
    // intermediate frame must fall strictly between dry and full strength.
    assert!(
        i16::from(mid[2]) - i16::from(mid[0]) < i16::from(ink[2]) - i16::from(ink[0]),
        "abrupt immersion: {white:?} -> {mid:?} -> {ink:?}"
    );
}
