//! Compare the retained terminal result with a fresh composition, including
//! the neighborhood vacated by a moving native glyph.
use super::motion::lightness;
use fluitty_render::{LayerCompositor, RetainedCompositor, TileCanvas};
use fluitty_scene_api::*;

const W: u16 = 32;
const H: u16 = 9;
const N: usize = (W * H) as usize;

fn cell(ch: char) -> CellRecord {
    CellRecord {
        glyph: GlyphRef::Scalar(ch),
        width: 1,
        fg: ColorSpec::truecolor(255, 255, 255),
        bg: ColorSpec::truecolor(22, 24, 29),
        ..Default::default()
    }
}

fn full(source: &[CellRecord], canvas: &TileCanvas, tints: &[CellBgTint]) -> Vec<CellRecord> {
    LayerCompositor::compose_cells_with_tints(
        H,
        W,
        source,
        canvas.view(),
        &[],
        None,
        &Default::default(),
        &[],
        None,
        tints,
    )
}

fn retained(source: &[CellRecord]) -> (RetainedCompositor, SessionId) {
    let mut g = RetainedCompositor::new(H, W);
    let session = g.alloc_session();
    let surface = g.alloc_surface();
    g.surface(surface, None, CellRect::new(0, 0, H, W), 1)
        .unwrap();
    g.set_surface_source(surface, SurfaceSourceRef::Session(session))
        .unwrap();
    g.publish_session_full(
        session,
        H,
        W,
        revision(1),
        source.to_vec(),
        ClusterTable::new(),
    );
    g.enable_subpixel_effects(2, 4).unwrap();
    (g, session)
}

fn revision(commit_seq: u64) -> SourceRevision {
    SourceRevision {
        pane_id: 1,
        commit_seq,
        ..Default::default()
    }
}

#[test]
fn moving_type_feathers_white_snow_and_restores_both_footprints() {
    let mut source = [cell(' '); N];
    let (mut g, session) = retained(&source);
    let snow: Vec<_> = (0..W * H)
        .map(|i| CellBgTint {
            row: i / W,
            col: i % W,
            alpha: 255,
            rgb: [255; 3],
            optics: None,
        })
        .collect();
    g.set_atmospheric_tints(&snow);
    g.commit(1);
    let cv = TileCanvas::new(W, H, 2, 4).unwrap();
    let mut old = None;
    for (n, column) in [Some(7), Some(24), Some(21), None].into_iter().enumerate() {
        let rev = 2 + n as u64;
        for (col, ch) in old
            .map(|x| (x, ' '))
            .into_iter()
            .chain(column.map(|x| (x, 'A')))
        {
            let i = usize::from(4 * W + col);
            source[i] = cell(ch);
            g.publish_session_span(session, revision(rev), 4, col, &source[i..=i], None)
                .unwrap();
        }
        g.commit(rev);
        let cells = g.committed_frame().cells;
        assert_eq!(cells, full(&source, &cv, &snow));
        if let Some(col) = column {
            let i = usize::from(4 * W + col);
            assert_eq!(cells[i].fg.rgb, [255; 3]);
            assert!(lightness(cells[i].fg.rgb) - lightness(cells[i].bg.rgb) >= 0.18);
            for (stride, radius) in [(1, 6), (usize::from(W), 3)] {
                for d in 1..=radius {
                    let at = d * stride;
                    assert_eq!(cells[i + at].bg, cells[i - at].bg);
                    assert!(
                        lightness(cells[i + at].bg.rgb) > lightness(cells[i + at - stride].bg.rgb)
                    );
                }
                assert_eq!(cells[i + radius * stride].bg.rgb, [255; 3]);
            }
        } else {
            assert!(cells.iter().all(|c| c.bg.rgb == [255; 3]));
        }
        old = column;
    }
}

#[test]
fn tagged_optical_samples_control_the_order_and_strength_of_each_channel() {
    let mut source = [cell(' '); N];
    source[..21].fill(cell('W'));
    let mut layers = vec![];
    let modes = [
        TintMode::CharOnly,
        TintMode::BackgroundOnly,
        TintMode::CharThenBackground,
        TintMode::BackgroundThenChar,
        TintMode::Simultaneous,
    ];
    for (col, mode) in modes.into_iter().enumerate() {
        layers.push(CellBgTint {
            row: 0,
            col: col as u16,
            rgb: [18, 113, 184],
            alpha: 64,
            optics: Some(VTTint {
                mode,
                optical: OpticalMode::Transmission,
                ..Default::default()
            }),
        });
    }
    for level in 0..=15 {
        layers.push(CellBgTint {
            row: 0,
            col: 5 + u16::from(level),
            rgb: [50, 164, 233],
            alpha: 255,
            optics: Some(VTTint {
                mode: TintMode::CharOnly,
                optical: OpticalMode::Saturation,
                saturation: VTSaturationRamp::level(level).unwrap(),
                ..Default::default()
            }),
        });
    }
    let cv = TileCanvas::new(W, H, 2, 4).unwrap();
    let cells = full(&source, &cv, &layers);
    for (i, (ink, paper)) in [
        (true, false),
        (false, true),
        (true, false),
        (false, true),
        (true, true),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            (cells[i].fg != source[i].fg, cells[i].bg != source[i].bg),
            (ink, paper)
        );
    }
    assert_eq!(cells[5], source[5]);
    assert_eq!(cells[20].fg.rgb, [50, 164, 233]);
    for pair in cells[5..21].windows(2) {
        assert!(pair[1].fg.rgb[0] < pair[0].fg.rgb[0]);
        assert_eq!(pair[1].bg, source[0].bg);
        assert!(lightness(pair[1].fg.rgb) - lightness(pair[1].bg.rgb) >= 0.18);
    }
}

#[test]
fn dense_snow_transitions_and_sparse_flakes_obey_actual_coverage() {
    let mut surface = TileCanvas::new(W, H, 2, 4).unwrap();
    let mut source = [cell(' '); N];
    source[0] = cell('T');
    for n in 1..=8 {
        for c in 0..W {
            surface.set_pixel(u32::from(c) * 2 + (n - 1) % 2, (n - 1) / 2, [255; 4]);
        }
        let frame = full(&source, &surface, &[]);
        assert_eq!(frame[0].glyph, source[0].glyph);
        let distant = frame[12];
        match n {
            1..=4 => {
                let GlyphRef::Scalar(ch) = distant.glyph else {
                    panic!("missing snow")
                };
                assert_eq!((ch as u32 - 0x2800).count_ones(), n);
                if n < 3 {
                    assert_eq!(frame[0], source[0]);
                }
            }
            5 => assert_eq!(distant.glyph, GlyphRef::Scalar('▅')),
            6 => assert_eq!(distant.glyph, GlyphRef::Scalar('▆')),
            7 => assert_eq!(distant.glyph, GlyphRef::Scalar('▁')),
            8 => {
                assert_eq!(distant.bg.rgb, [255; 3]);
                assert!(lightness(frame[0].fg.rgb) - lightness(frame[0].bg.rgb) >= 0.18);
                assert!(lightness(frame[0].bg.rgb) < lightness(frame[3].bg.rgb));
                assert!(lightness(frame[3].bg.rgb) < lightness(distant.bg.rgb));
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn storm_over_water_matches_fresh_composition_through_local_edits_and_release() {
    let mut source = [cell(' '); N];
    let i = usize::from(4 * W + 9);
    source[i] = cell('X');
    source[i].bg = ColorSpec::truecolor(12, 167, 82);
    let (mut g, session) = retained(&source);
    let cv = TileCanvas::new(W, H, 2, 4).unwrap();
    let mut tints = Vec::new();
    for (n, flash) in [0, 32, 127, 233, 180, 50, 0, 0].into_iter().enumerate() {
        let rev = n as u64 + 1;
        tints.clear();
        if n != 7 {
            for x in 6..=12 {
                for (optical, mode, rgb, alpha) in [
                    (
                        OpticalMode::Transmission,
                        TintMode::BackgroundThenChar,
                        [7, 70, 142],
                        196,
                    ),
                    (
                        OpticalMode::Attenuation,
                        TintMode::Simultaneous,
                        [24, 28, 50],
                        95,
                    ),
                    (
                        OpticalMode::Illumination,
                        TintMode::Simultaneous,
                        [230, 241, 255],
                        flash,
                    ),
                ] {
                    if alpha != 0 {
                        tints.push(CellBgTint {
                            row: 4,
                            col: x,
                            alpha,
                            rgb,
                            optics: Some(VTTint {
                                mode,
                                optical,
                                ..Default::default()
                            }),
                        });
                    }
                }
            }
        }
        if n == 3 {
            source[i].glyph = GlyphRef::Scalar('Z');
            source[i].attrs = CellAttrs(CellAttrs::REVERSE);
            g.publish_session_span(session, revision(rev), 4, 9, &source[i..=i], None)
                .unwrap();
        }
        g.set_atmospheric_tints(&tints);
        g.commit(rev);
        let actual = g.committed_frame().cells;
        for (idx, (a, b)) in actual.iter().zip(full(&source, &cv, &tints)).enumerate() {
            assert_eq!(*a, b, "frame {n} cell {idx}");
        }
        if tints.is_empty() {
            assert_eq!(actual, source);
        }
    }
}

// A and B. A neutral material changes brightness over the same two
// native labels, exhausting foreground headroom before dimming the snow.
#[test]
fn gray_front_reaches_the_white_ceiling_and_retreats() {
    let mut source = [cell(' '); N];
    for (col, text, v) in [(5, "Gray", 128), (21, "White", 255)] {
        for (x, ch) in text.chars().enumerate() {
            let c = &mut source[4 * usize::from(W) + col + x];
            *c = cell(ch);
            c.fg = ColorSpec::truecolor(v, v, v);
        }
    }
    let (mut g, _) = retained(&source);
    let cv = TileCanvas::new(W, H, 2, 4).unwrap();
    let mut strip = super::motion::Strip::new("gray-front");
    let mut layer: Vec<_> = (0..W * H)
        .map(|i| CellBgTint {
            row: i / W,
            col: i % W,
            alpha: 255,
            rgb: [0; 3],
            optics: None,
        })
        .collect();
    for (n, v) in [40, 85, 128, 160, 210, 255, 160, 85, 40]
        .into_iter()
        .enumerate()
    {
        for t in &mut layer {
            t.rgb = [v; 3];
        }
        g.set_atmospheric_tints(&layer);
        g.commit(1 + n as u64);
        let actual = g.committed_frame().cells;
        assert_eq!(actual, full(&source, &cv, &layer));
        for (a, b) in actual.iter().zip(source) {
            if b.glyph == GlyphRef::Scalar(' ') {
                continue;
            }
            assert_eq!(a.glyph, b.glyph);
            assert!(lightness(a.fg.rgb) - lightness(a.bg.rgb) >= 0.18);
            assert!(a.fg.rgb >= b.fg.rgb);
        }
        assert_eq!(actual[0].bg.rgb, [v; 3]);
        strip.record_cells(W, H, n as u64 * 160_000_000, &format!("Gray {v}"), actual);
    }
    strip.finish();
}
