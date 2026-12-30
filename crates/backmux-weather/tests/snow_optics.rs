//! Signed readability is tested on the final 8-bit RGB values. The original
//! endpoint and an intentionally wrong sign must never satisfy the same test.
#[path = "support/motion.rs"]
mod motion;
#[path = "support/optical_layers.rs"]
mod optical_layers;
use backmux_weather::{package, preset};
use fluitty_core::{EngineWorld, SourceGlyphSeed};
use fluitty_render::enforce_readability;
use fluitty_scene_api::*;
use motion::lightness;

#[test]
fn snow_cannot_pass_by_becoming_brighter_than_the_letter() {
    let policy = ReadabilityPolicy::default();
    let flags = SemanticFlags(SemanticFlags::TEXT_GLYPH);
    for v in [30, 128, 220, 240, 255] {
        let native = ColorSpec::truecolor(v, v, v);
        let (fg, bg) = enforce_readability(native, [22, 24, 29], [255; 3], flags, &policy);
        let signed = lightness(fg.rgb) - lightness(bg);
        assert!(
            signed >= 0.18,
            "native {native:?}, output {fg:?} on {bg:?}, signed {signed}"
        );
        assert!(lightness(fg.rgb) >= lightness(native.rgb));
    }
}

#[test]
fn blizzard_preserves_white_and_colored_type_over_the_bank() {
    const COLS: u16 = 48;
    const ROWS: u16 = 14;
    let mut world = EngineWorld::new(Default::default());
    world.sync_source_glyphs(COLS, ROWS, &[]);
    let mut report = preset("blizzard").unwrap();
    report.precip_rate_scale = 5.;
    report.inhabitants = false;
    world.install_package(&package(&report)).unwrap();
    let mut strip = motion::Strip::new("snowbank");
    let mut blank = CellRecord {
        width: 1,
        ..Default::default()
    };
    blank.fg.rgb = [216, 218, 223];
    blank.bg.rgb = [22, 24, 29];
    let mut native = vec![blank; usize::from(COLS * ROWS)];
    let mut glyphs = vec![];
    for (x, text, rgb) in [
        (8, "North", [255, 255, 255]),
        (30, "Ridge", [180, 219, 255]),
    ] {
        for (col, ch) in (x..).zip(text.chars()) {
            let row = ROWS - 1;
            let i = usize::from(row * COLS + col);
            native[i] = CellRecord {
                glyph: GlyphRef::Scalar(ch),
                fg: ColorSpec::truecolor(rgb[0], rgb[1], rgb[2]),
                semantic: SemanticFlags(SemanticFlags::TEXT_GLYPH),
                ..blank
            };
            glyphs.push(SourceGlyphSeed::from_char(1, 1, row, col, ch, rgb, true));
        }
    }
    world.sync_source_glyphs(COLS, ROWS, &glyphs);
    strip.cells(&native);
    let mut initial = None;
    for (i, label) in [
        "Clear",
        "First flakes",
        "Snow builds",
        "Drifting",
        "Bank",
        "Deep snow",
    ]
    .iter()
    .enumerate()
    {
        let n = [0, 45, 45, 90, 180, 180][i];
        for _ in 0..n {
            world.step_ns(16_000_000);
        }
        let frame = strip.sample(&mut world, label);
        for g in &glyphs {
            let j = usize::from(g.row * COLS + g.col);
            let cell = frame[j];
            assert_eq!(native[j].glyph, cell.glyph);
            assert_eq!(native[j].width, cell.width);
            if cell.bg != native[j].bg {
                let signed = lightness(cell.fg.rgb) - lightness(cell.bg.rgb);
                assert!(signed >= 0.18, "{label} column {} signed {signed}", g.col);
            }
        }
        let start = usize::from((ROWS - 1) * COLS);
        let row = &frame[start..];
        if i == 0 {
            initial = Some(row[10].bg);
        }
        if i == 5 {
            assert_ne!(initial, Some(row[10].bg));
            for (x, c) in row.iter().enumerate().take(35).skip(8) {
                if (13..30).contains(&x) {
                    assert!(
                        c.bg != blank.bg || c.glyph != blank.glyph,
                        "missing column {x}"
                    );
                } else {
                    assert_ne!(c.bg, blank.bg, "missing material behind letter at {x}");
                }
            }
        }
    }
    strip.finish();
    assert!(world.ledger().verify_closure());
}

#[test]
fn gray_type_lifts_before_material_dims_and_respects_the_preferred_channel() {
    let mut policy = ReadabilityPolicy::default();
    let flags = SemanticFlags(SemanticFlags::TEXT_GLYPH);
    let ink = ColorSpec::truecolor(128, 128, 128);
    let mut prev = ink.rgb;
    for gray in [32, 100, 120, 140, 160, 180, 220, 255] {
        let (fg, bg) = enforce_readability(ink, [22, 24, 29], [gray; 3], flags, &policy);
        assert!(lightness(fg.rgb) - lightness(bg) >= 0.18);
        assert!(fg.rgb >= prev);
        if gray <= 180 {
            assert_eq!(bg, [gray; 3]);
        }
        prev = fg.rgb;
    }
    assert_eq!(prev, [255; 3]);
    for (pref, lift, dim) in [
        (BalancePreference::PreferBrightenText, true, false),
        (BalancePreference::PreferDimBackground, false, true),
        (BalancePreference::Balanced, true, true),
    ] {
        policy.optics.preference = pref;
        let (fg, bg) = enforce_readability(ink, [22, 24, 29], ink.rgb, flags, &policy);
        assert_eq!(fg.rgb > ink.rgb, lift);
        assert_eq!(bg < ink.rgb, dim);
        assert!(lightness(fg.rgb) - lightness(bg) >= 0.18);
    }
}
