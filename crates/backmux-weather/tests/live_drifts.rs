#[path = "support/gap.rs"]
mod gap;
use backmux_weather::{EffectControls, EnvironmentReport, SnowSeverity};
use fluitty_core::{hydro::UNIT, EngineWorld};
use fluitty_host_adapter::HostEngineSession;
use fluitty_scene_api::{
    BoundaryCutPhase, CellRecord, ClusterTable, GlyphRef, LayoutRevision, SemanticFlags,
    SourceRevision, TerminalSnapshotView, ViewProfile,
};
use gap::without_cell_dots;

const W: usize = 56;
const H: usize = 19;
const DT: u64 = 16_000_000;

fn edit(s: &mut HostEngineSession, revision: u64, lines: &[(usize, &str)]) -> Vec<CellRecord> {
    let mut cells = vec![CellRecord::default(); W * H];
    for &(row, line) in lines {
        for (x, ch) in line.chars().enumerate().filter(|(_, c)| *c != ' ') {
            cells[row * W + x + 3] = CellRecord {
                glyph: GlyphRef::Scalar(ch),
                width: 1,
                fg: fluitty_scene_api::ColorSpec::truecolor(255, 218, 139),
                semantic: SemanticFlags(SemanticFlags::TEXT_GLYPH),
                ..Default::default()
            };
        }
    }
    for c in &mut cells {
        c.bg = fluitty_scene_api::ColorSpec::truecolor(23, 31, 43);
    }
    s.sync_snapshot(&TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 1,
            buffer_epoch: 1,
            commit_seq: revision,
            ..Default::default()
        },
        scroll: Default::default(),
        rows: H as u16,
        cols: W as u16,
        cursor_row: 0,
        cursor_col: 0,
        cursor_visible: false,
        cells: &cells,
        clusters: &ClusterTable::new(),
        layout: &LayoutRevision {
            layout_seq: 1,
            rows: H as u16,
            cols: W as u16,
            ..Default::default()
        },
    })
    .unwrap();
    cells
}

fn capture(s: &HostEngineSession, cells: &[CellRecord], title: &str) {
    let frame = s.compose_cells(Some(1), H as u16, W as u16, cells, &[], None);
    for (row, base) in cells.as_chunks::<W>().0.iter().enumerate() {
        if let (Some(first), Some(last)) = (
            base.iter().position(|c| c.glyph != GlyphRef::Blank),
            base.iter().rposition(|c| c.glyph != GlyphRef::Blank),
        ) {
            for x in first..=last {
                let dst = frame[row * W + x];
                if base[x].glyph == GlyphRef::Blank && dst.glyph != GlyphRef::Blank {
                    let mut mask = 0u32;
                    for (k, bit) in [1, 8, 2, 16, 4, 32, 64, 128].into_iter().enumerate() {
                        let px = (2 * x + k % 2) as u32;
                        let py = (4 * row + k / 2) as u32;
                        if s.canvas().view().pixel(px, py).unwrap()[3] >= 96 {
                            mask |= bit;
                        }
                    }
                    assert_ne!(mask, 0, "{title} ghost at {row},{x}");
                    match dst.glyph {
                        GlyphRef::Scalar(' ' | '▅' | '▆' | '▁') => {
                            assert!(mask.count_ones() >= 4)
                        }
                        GlyphRef::Scalar(ch) => assert_eq!(ch as u32, 0x2800 + mask),
                        _ => panic!("unexpected gap glyph"),
                    }
                    if mask.count_ones() == 1 {
                        assert_eq!(dst.bg, without_cell_dots(s, cells, row, x));
                    }
                    continue;
                }
                assert_eq!(
                    frame[row * W + x].glyph,
                    base[x].glyph,
                    "{title} row {row} column {x}"
                );
            }
        }
    }
    if std::env::var_os("FLUITTY_CAPTURE_RGB").is_some() {
        print!("BG ");
        for c in &frame {
            let [r, g, b] = c.bg.rgb;
            print!("{r:02x}{g:02x}{b:02x}");
        }
        println!();
        print!("RGB ");
        for c in &frame {
            let [r, g, b] = c.fg.rgb;
            print!("{r:02x}{g:02x}{b:02x}");
        }
        println!();
    }
    println!("--- {title} ---");
    for row in frame.as_chunks::<W>().0 {
        println!(
            "{}",
            row.iter()
                .map(|c| match c.glyph {
                    GlyphRef::Scalar(ch) => ch,
                    _ => ' ',
                })
                .collect::<String>()
        );
    }
}

fn conserved(w: &EngineWorld) {
    let m = w.material_state();
    assert_eq!(m.film.as_ref().unwrap().total(), 0);
    let bound = m
        .bed
        .as_ref()
        .unwrap()
        .stock
        .iter()
        .map(|c| c.bound)
        .sum::<u64>()
        + m.caps.values().map(|c| c.units()).sum::<u64>()
        + m.phase.falling.iter().map(|p| p.mass).sum::<u64>();
    assert_eq!(bound, w.ledger().loose * UNIT);
    assert!(w.ledger().verify_closure());
}

#[test]
fn blizzard_live_edits_and_cold_landing_replay() {
    let mut s = HostEngineSession::new(
        1,
        ViewProfile {
            cols: W as u16,
            rows: H as u16,
            epoch: 1,
            endpoint_id: 1,
            ..Default::default()
        },
        Default::default(),
    )
    .unwrap();
    let text = "Window 1   Ctrl Space   Terminal";
    let base = edit(&mut s, 1, &[(4, text), (10, "Network status   Online")]);
    let mut report = EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Blizzard,
        precip_rate_scale: 2.,
        wind_x: 0.25,
        ..Default::default()
    };
    s.apply_environment_report(&report);
    for _ in 0..400 {
        s.step_ns(DT);
    }
    capture(&s, &base, "Blizzard");
    // Stop new emission so every remaining sample can be attributed to stored stock.
    report.precip_rate_scale = 0.;
    s.apply_environment_report(&report);
    for _ in 0..1450 {
        s.step_ns(DT);
    }
    capture(&s, &base, "Settled");
    assert_eq!(s.world().pool().total_particles(), 0);
    conserved(s.world());
    let m = s.world().material_state();
    assert!(m.caps.len() >= 12, "caps {}", m.caps.len());
    let mut samples = Vec::new();
    s.world().collect_active_samples(None, &mut samples);
    for &i in m.caps.keys() {
        assert_eq!(s.world().occupancy()[i], 1);
        for x in [2 * (i % W), 2 * (i % W) + 1] {
            assert!(
                samples
                    .iter()
                    .any(|p| p.x_px as usize == x && p.y_px as usize + 1 == 4 * (i / W)),
                "missing x={x} at {i}"
            );
        }
    }
    for p in &samples {
        if p.y_px < 44 {
            let col = p.x_px as usize / 2;
            assert!(m
                .caps
                .keys()
                .any(|i| i % W == col && (1..=5).contains(&(4 * (i / W) as i32 - p.y_px as i32))));
        }
    }
    let edited = edit(&mut s, 2, &[(4, "Window"), (8, "Network status   Online")]);
    assert!(!s.world().material_state().phase.falling.is_empty());
    let cp = s
        .world()
        .capture_checkpoint(1, BoundaryCutPhase::PostBoundaryInput, vec![]);
    let mut replay = EngineWorld::new(Default::default());
    replay.restore_checkpoint(&cp).unwrap();
    for _ in 0..60 {
        s.step_ns(DT);
        replay.step_ns(DT);
        conserved(s.world());
        assert_eq!(s.world().simulation_digest(), replay.simulation_digest());
    }
    capture(&s, &edited, "Edited and scrolled");
    s.world().collect_active_samples(None, &mut samples);
    // A parcel shed from row 4 may land on the newly scrolled row 8.
    // Neither the erased columns nor the former row 10 can support it.
    let after = s.world().material_state();
    assert!(after.phase.falling.is_empty());
    assert!(after.caps.keys().any(|i| i / W == 8));
    for p in samples.iter().filter(|p| p.y_px < 44) {
        let col = p.x_px as usize / 2;
        assert!([4, 8].into_iter().any(|row| {
            let i = row * W + col;
            matches!(edited[i].glyph, GlyphRef::Scalar(_))
                && after.caps.contains_key(&i)
                && (1..=5).contains(&(4 * row as i32 - p.y_px as i32))
        }));
    }
    let clear = edit(&mut s, 3, &[]);
    for _ in 0..60 {
        s.step_ns(DT);
    }
    capture(&s, &clear, "Cleared");
    conserved(s.world());
    assert!(s.world().material_state().caps.is_empty());
    assert!(s.world().material_state().phase.falling.is_empty());
    s.world().collect_active_samples(None, &mut samples);
    assert!(samples.iter().all(|p| p.y_px >= 44));
    let mut heights = [0; 2 * W];
    for p in samples {
        heights[p.x_px as usize] += 1;
    }
    assert!(heights.iter().max().unwrap() - heights.iter().min().unwrap() >= 3);
}

#[test]
fn frozen_deposit_drops_once_on_live_clear_and_on_restore_without_support() {
    use fluitty_core::SourceGlyphSeed;
    use fluitty_scene_api::matter::{Action, MatterScene};

    let mut w = EngineWorld::new(Default::default());
    let glyph = SourceGlyphSeed::from_char(1, 1, 3, 1, 'x', [255; 3], true);
    w.sync_source_glyphs(4, 10, &[glyph]);
    w.apply_environment_report(&EnvironmentReport {
        ambient_c: -1.5,
        rain_flux: 1.,
        precip_rate_scale: 5.,
        ..Default::default()
    });
    let mut film_only = w.drive().unwrap().clone();
    film_only.surface_flow = false;
    w.execute(Action::Drive(film_only));
    for _ in 0..240 {
        w.step_ns(DT);
    }
    let mut samples = Vec::new();
    w.collect_active_samples(None, &mut samples);
    for x in [2, 3] {
        assert!(samples
            .iter()
            .any(|p| p.alpha == 240 && p.x_px == x && p.y_px == 16));
    }
    for p in samples.iter().filter(|p| p.alpha == 190) {
        assert!(samples
            .iter()
            .any(|q| q.alpha == 190 && q.x_px == (p.x_px ^ 1) && q.y_px == p.y_px));
    }
    assert!(samples.iter().any(|p| p.alpha == 190));
    let mass = w.material_state().film.as_ref().unwrap().stored(13).2;
    assert!(mass > 0);
    let raw = w.snapshot().unwrap();
    let mut restored = EngineWorld::new(Default::default());
    restored.sync_source_glyphs(4, 10, &[]);
    assert_eq!(restored.execute(Action::Restore(raw)), 1);
    w.sync_source_glyphs(4, 10, &[]);
    for world in [&mut w, &mut restored] {
        for _ in 0..2 {
            let m = world.material_state();
            assert_eq!(m.phase.falling.len(), 1);
            assert_eq!(m.phase.falling[0].mass, mass);
            assert_eq!(m.phase.attached(m.film.as_ref().unwrap()).count(), 0);
            world.collect_active_samples(None, &mut samples);
            assert!(samples.iter().all(|p| p.alpha != 240));
            world.sync_source_glyphs(4, 10, &[]);
        }
    }
}

#[test]
fn unbound_profile_alone_varies_with_exposure_and_wind() {
    use fluitty_core::SourceGlyphSeed;
    use fluitty_scene_api::matter::{Action, MatterScene};
    let profile = |shelter: bool, wind: f32| {
        let mut w = EngineWorld::new(Default::default());
        let ledges = if shelter {
            vec![SourceGlyphSeed::from_char(1, 1, 4, 9, 'x', [255; 3], true)]
        } else {
            vec![]
        };
        w.sync_source_glyphs(W as u16, H as u16, &ledges);
        w.apply_environment_report(&EnvironmentReport {
            ambient_c: -1.5,
            snow_severity: SnowSeverity::Blizzard,
            precip_rate_scale: 2.,
            wind_x: wind,
            ..Default::default()
        });
        let mut d = w.drive().unwrap().clone();
        d.capacity = 0;
        w.execute(Action::Drive(d));
        for _ in 0..400 {
            w.step_ns(DT);
        }
        assert_eq!(w.pool().total_particles(), 0);
        conserved(&w);
        let bed = w.material_state().bed.as_ref().unwrap();
        assert!(bed.stock.iter().all(|c| c.bound == 0));
        bed.stock.iter().map(|c| c.depth).collect::<Vec<_>>()
    };
    let open = profile(false, 0.);
    let sheltered = profile(true, 0.);
    assert!(sheltered[9 * 8] < open[9 * 8]);
    assert_eq!(sheltered[30 * 8], open[30 * 8]);
    assert_ne!(profile(false, 0.8), open);
    assert!(open.windows(2).all(|pair| (pair[0] - pair[1]).abs() < 1.01));
    assert!(
        open.iter().copied().fold(f32::MIN, f32::max)
            - open.iter().copied().fold(f32::MAX, f32::min)
            > 8.
    );
}

#[test]
fn terminal_weather_sequence() {
    use backmux_weather::EnvImpulse;
    let mut s = HostEngineSession::new(
        1,
        ViewProfile {
            cols: W as u16,
            rows: H as u16,
            epoch: 1,
            endpoint_id: 1,
            ..Default::default()
        },
        Default::default(),
    )
    .unwrap();
    let lines = [
        (4, "Window 1   (Ctrl-Space 1)"),
        (5, "• Router status     online"),
        (6, "• Peer connections  12 active"),
        (7, "• Interface         eth0"),
        (10, "• Uplink latency    24 ms"),
        (11, "• Queue depth       0"),
    ];
    let cells = edit(&mut s, 1, &lines);
    s.apply_environment_report(&EnvironmentReport {
        ambient_c: -1.5,
        snow_severity: SnowSeverity::Blizzard,
        wind_x: 0.35,
        precip_rate_scale: 1.,
        ..Default::default()
    });
    for _ in 0..938 {
        s.step_ns(DT);
    }
    capture(&s, &cells, "Blizzard 15s");
    conserved(s.world());
    let mut samples = Vec::new();
    s.world().collect_active_samples(None, &mut samples);
    for rgb in [
        [244, 249, 255],
        [194, 212, 234],
        [244, 248, 255],
        [210, 222, 238],
        [168, 184, 206],
    ] {
        assert!(
            samples.iter().any(|p| p.rgb == rgb),
            "missing stratum {rgb:?}"
        );
    }
    for (&i, cap) in &s.world().material_state().caps {
        assert!(i / W > 0 && s.world().occupancy()[i - W] == 0);
        assert!(cap.0.iter().all(|&half| half <= 5 * UNIT / 2));
    }
    let lifted = s.world().material_state().phase.falling.len();
    s.apply_env_impulse(EnvImpulse::ScrollUpdraft {
        col_start: 0,
        col_end: W as u16,
        top_row: 0,
        bottom_row: H as u16,
        lines_up: 3,
    });
    assert!(s.world().material_state().phase.falling.len() > lifted);
    assert!(s
        .world()
        .material_state()
        .phase
        .falling
        .iter()
        .any(|p| p.speed < 0.));
    let scrolled = edit(
        &mut s,
        2,
        &[
            (3, lines[2].1),
            (4, lines[3].1),
            (7, "• Uplink latency    16 ms"),
            (8, lines[5].1),
        ],
    );
    for _ in 0..9 {
        s.step_ns(DT);
        conserved(s.world());
    }
    capture(&s, &scrolled, "Scroll and edit");
    s.spawn_snowman(0.75);
    for _ in 0..30 {
        s.step_ns(DT);
    }
    assert_eq!(s.snowman_count(), 1);
    capture(&s, &scrolled, "Snowman");

    s.apply_environment_report(&EnvironmentReport {
        ambient_c: 7.,
        rain_flux: 0.75,
        wind_x: 0.55,
        upper_wind_x: Some(-0.6),
        gustiness: 0.45,
        drainage: 2,
        precip_rate_scale: 1.,
        thunder_intensity: 1.,
        ..Default::default()
    });
    for _ in 0..90 {
        s.step_ns(DT);
    }
    for lateral in [false, true] {
        s.apply_env_impulse(EnvImpulse::LightningStrike {
            sheet_cloud_to_cloud: Some(lateral),
        });
        s.step_ns(DT);
        let stock = s.environment_stock();
        assert_eq!(stock.cloud_to_cloud_sheet, lateral);
        assert!(stock.active_lightning_segments > if lateral { 96 } else { 64 });
        capture(
            &s,
            &scrolled,
            if lateral {
                "Thunderstorm sheet"
            } else {
                "Thunderstorm ground"
            },
        );
        let cp = s
            .world()
            .capture_checkpoint(1, BoundaryCutPhase::PostBoundaryInput, vec![]);
        let mut other = EngineWorld::new(Default::default());
        other.restore_checkpoint(&cp).unwrap();
        for n in 1..=15 {
            s.step_ns(DT);
            other.step_ns(DT);
            if n == 4 || n == 15 {
                assert_eq!(s.world().simulation_digest(), other.simulation_digest());
                s.world().collect_active_samples(None, &mut samples);
                let mut replay = Vec::new();
                other.collect_active_samples(None, &mut replay);
                assert_eq!(samples, replay);
            }
        }
    }
    for _ in 0..900 {
        s.step_ns(DT);
    }
    capture(&s, &scrolled, "Basin");
    assert!(s.world().ledger().verify_closure());
}
