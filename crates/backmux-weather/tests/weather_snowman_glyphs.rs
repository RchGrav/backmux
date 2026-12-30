//! End-to-end public API tests for:
//! 1. Parameterized rain/snow precipitation blending & wind at the plan boundary
//! 2. Visible thermal thaw actively removing parked snow grains & reclaiming slots
//! 3. Rolling snowballs, parked-snow scooping, 3-tier snowman stacking, topple & thaw
//! 4. Real glyph coverage (embedded ASCII/box bitmaps + host 8x16 / 16x16 Unifont)

use backmux_weather::EffectControls;
use backmux_weather::{living_type_plan, weather_memory_plan};
use fluitty_core::{
    downsample_unifont_bitmap, embedded_glyph_mask, DEFAULT_SOLID_MATERIAL as MATERIAL_SNOW,
};
use fluitty_host_adapter::{HostEngineSession, PointerGrabOutcome};
use fluitty_scene_api::{
    CaptureKind, CellRecord, ClusterTable, ColorSpec, ComposedCellFrame, GlyphMaskFidelity,
    GlyphRef, LayoutRevision, Osc8LinkTable, OutputProgress, ParamValue, PointerPhase,
    ScrollLineage, SemanticFlags, SourceRevision, TerminalModeWant, TerminalSnapshotView, Vec3,
    ViewProfile, WorldConfig,
};

fn make_session(cols: u16, rows: u16) -> HostEngineSession {
    HostEngineSession::new(
        10,
        ViewProfile {
            cols,
            rows,
            endpoint_id: 10,
            epoch: 1,
            ..Default::default()
        },
        WorldConfig {
            settle_dwell_ms: 32,
            ..Default::default()
        },
    )
    .expect("session")
}

#[test]
fn plan_boundary_rain_snow_blending_wind_and_rain_slot_reclamation() {
    let (cols, rows) = (40u16, 12u16);
    let mut session = make_session(cols, rows);
    let id = session
        .install_plan(weather_memory_plan())
        .expect("install");

    // 1. Blended sleet/rain+snow with wind and custom colors via plan params only.
    session
        .set_plan_param(id, "snow_emit", "rain_mix", ParamValue::Float(0.5))
        .expect("rain_mix");
    session
        .set_plan_param(id, "snow_emit", "wind_x", ParamValue::Float(3.5))
        .expect("wind_x");
    session
        .set_plan_param(
            id,
            "snow_emit",
            "rain_rgb",
            ParamValue::Vec3(Vec3::new(90.0, 165.0, 255.0)),
        )
        .expect("rain_rgb");
    for _ in 0..45 {
        session.step_ns(16_000_000);
    }
    assert!(session.world().ledger().verify_closure());
    assert!(session.world().telemetry().memory.live_bytes > 0);

    // 2. Pure rain (`rain_mix = 1.0`, `rate_per_sec = 220`): raindrops impact, splash,
    //    and reclaim ParticlePool slots so pool size reaches steady state (never grows unbounded).
    session
        .set_plan_param(id, "snow_emit", "rain_mix", ParamValue::Float(1.0))
        .expect("pure rain");
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(220.0))
        .expect("rain rate");
    for _ in 0..90 {
        session.step_ns(16_000_000);
    }
    let rain_mid = session.world().pool().total_particles();
    for _ in 0..120 {
        session.step_ns(16_000_000);
    }
    let rain_late = session.world().pool().total_particles();
    assert!(
        rain_late <= rain_mid + 30 && rain_late < 300,
        "impacted rain drops must reclaim slots at steady state (mid={rain_mid}, late={rain_late})"
    );
    assert!(session.world().ledger().verify_closure());

    // 3. Stop precipitation -> remaining raindrops drain and world returns to 0 wakes (`P01`).
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(0.0))
        .expect("stop rain");
    for _ in 0..350 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert_eq!(session.next_deadline_ns(), None);
    assert!(session.world().ledger().verify_closure());
}

#[test]
fn visible_thermal_thaw_removes_parked_snow_grains_and_clears_canvas() {
    let (cols, rows) = (36u16, 12u16);
    let mut session = make_session(cols, rows);
    let id = session
        .install_plan(weather_memory_plan())
        .expect("install");

    // Accumulate a snowbank then stop snowfall until settled at 0 wakes.
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(260.0))
        .expect("heavy snow");
    for _ in 0..50 {
        session.step_ns(16_000_000);
    }
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(0.0))
        .expect("stop snow");
    for _ in 0..400 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    let parked_before = session.world().pool().settled_count_of(MATERIAL_SNOW);
    assert!(
        parked_before > 30,
        "expected parked snowbank, got {parked_before}"
    );
    assert_eq!(session.next_deadline_ns(), None);

    // Raise ambient_c > 0 -> wakes engine, visibly removes ALL parked grains, then sleeps.
    session
        .set_plan_param(id, "solar_thaw", "ambient_c", ParamValue::Float(8.0))
        .expect("warm up");
    assert!(
        session.next_deadline_ns().is_some(),
        "positive ambient_c with parked snow must wake scheduler"
    );
    for _ in 0..400 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert_eq!(session.world().pool().settled_count_of(MATERIAL_SNOW), 0);
    assert_eq!(session.world().pool().total_particles(), 0);
    assert_eq!(session.next_deadline_ns(), None);
    assert!(session.world().ledger().verify_closure());
    assert!(session.world().ledger().vapor > 0);
}

#[test]
fn rolling_snowball_scoops_parked_snow_stacks_snowman_and_melts_on_thaw() {
    let (cols, rows) = (44u16, 14u16);
    let mut session = make_session(cols, rows);
    let id = session
        .install_plan(weather_memory_plan())
        .expect("install");

    // Seed a generous settled snowbank across the floor.
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(320.0))
        .expect("snow");
    for _ in 0..60 {
        session.step_ns(16_000_000);
    }
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(0.0))
        .expect("stop");
    for _ in 0..400 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    let parked_before = session.world().pool().settled_count_of(MATERIAL_SNOW);
    assert!(parked_before > 50);

    // Primary button always forwards to host (`C13`).
    assert_eq!(
        session.handle_pointer_event(false, PointerPhase::Down, 10.0, f32::from(rows - 1)),
        PointerGrabOutcome::ForwardToHost
    );

    // Secondary-button grab & horizontal roll scoops parked snow grains and grows ball mass.
    let floor_row = f32::from(rows - 1);
    assert_eq!(
        session.handle_pointer_event(true, PointerPhase::Down, 6.0, floor_row),
        PointerGrabOutcome::ConsumedByEffect
    );
    let initial_balls = session.snowball_count();
    for step in 1..=20 {
        session.handle_pointer_event(true, PointerPhase::Drag, 6.0 + step as f32, floor_row);
    }
    session.handle_pointer_event(true, PointerPhase::Up, 26.0, floor_row);
    let parked_after = session.world().pool().settled_count_of(MATERIAL_SNOW);
    assert!(
        initial_balls == 1 && parked_after < parked_before,
        "rolling snowball must scoop parked grains ({parked_before} -> {parked_after})"
    );
    assert!(session.world().ledger().held_in_entities > 0);

    // Spawn a 3-tier snowman explicitly via HostEngineSession::spawn_snowman (generic EmitParticles
    // never creates snowmen per RC2 §1), verify it renders multi-color Braille, settles to 0 wakes
    // (`P01`), and melts under thaw.
    session.spawn_snowman(0.5);
    session.step_ns(16_000_000);
    assert_eq!(session.snowman_count(), 1);

    let cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    let clusters = ClusterTable::new();
    let links = Osc8LinkTable::new();
    let frame = ComposedCellFrame {
        revision: 1,
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &[],
    };
    let slice = session
        .present_composed(&frame, None, &TerminalModeWant::default())
        .expect("present snowman");
    let wire = String::from_utf8_lossy(slice.bytes);
    assert!(wire.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)));
    let (bid, blen) = (slice.batch_id, slice.bytes.len());
    session
        .output_mut()
        .on_output_progress(OutputProgress::WriteAccepted {
            endpoint_id: 10,
            epoch: 1,
            batch_id: bid,
            bytes_written: blen,
            batch_complete: true,
        });

    // Step until snowman settles into zero-cost dormancy.
    for _ in 0..300 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert_eq!(session.next_deadline_ns(), None);

    // Positive ambient_c visibly melts the snowman completely and returns to 0 wakes.
    session
        .set_plan_param(id, "solar_thaw", "ambient_c", ParamValue::Float(10.0))
        .expect("thaw snowman");
    for _ in 0..500 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert_eq!(session.snowman_count(), 0);
    assert_eq!(session.snowball_count(), 0);
    assert_eq!(session.next_deadline_ns(), None);
    assert!(session.world().ledger().verify_closure());
}

#[test]
fn real_glyph_coverage_embedded_ascii_and_host_unifont_bitmaps() {
    // 1. Real typographic ASCII shapes (not hash noise):
    //    '_' only occupies bottom row (bits 6,7); '-' only row 1 (bits 1,4);
    //    'I' occupies left column (bits 0,1,2,6); ' ' is empty.
    let (m_space, _, f_sp) = embedded_glyph_mask(' ');
    let (m_under, _, f_u) = embedded_glyph_mask('_');
    let (m_dash, _, f_d) = embedded_glyph_mask('-');
    let (m_i, _, f_i) = embedded_glyph_mask('I');
    assert_eq!(m_space, 0);
    assert_eq!(f_sp, GlyphMaskFidelity::EmbeddedBitmap);
    assert_eq!(m_under, (1 << 6) | (1 << 7));
    assert_eq!(m_dash, (1 << 1) | (1 << 4));
    assert_eq!(m_i, (1 << 0) | (1 << 1) | (1 << 2) | (1 << 6));
    assert_eq!(
        (f_u, f_d, f_i),
        (
            GlyphMaskFidelity::EmbeddedBitmap,
            GlyphMaskFidelity::EmbeddedBitmap,
            GlyphMaskFidelity::EmbeddedBitmap
        )
    );

    // 2. Host Unifont 8x16 (narrow) and 16x16 (wide) bitmap downsampling.
    static NARROW_TOP_BAR: [u8; 16] = [0xFF, 0xFF, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let (nm, nw) = downsample_unifont_bitmap(&NARROW_TOP_BAR, false).expect("narrow");
    assert_eq!(nw, 1);
    assert_eq!(nm, (1 << 0) | (1 << 3));

    static WIDE_DIAG: [u8; 32] = [
        0xF0, 0x00, 0xF0, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0x00, 0x0F, 0x00, 0x0F,
    ];
    let (wm, ww) = downsample_unifont_bitmap(&WIDE_DIAG, true).expect("wide");
    assert_eq!(ww, 2);
    assert_eq!(wm, (1 << 0) | (1 << (8 + 7)));

    // 3. HostEngineSession::sync_snapshot_with_font feeds real host bitmaps into living_type_plan.
    let (cols, rows) = (20u16, 8u16);
    let mut session = make_session(cols, rows);
    let mut cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    cells[2 * usize::from(cols) + 4] = CellRecord {
        glyph: GlyphRef::Scalar('雪'),
        width: 2,
        semantic: SemanticFlags(SemanticFlags::TEXT_GLYPH),
        fg: ColorSpec::truecolor(230, 245, 255),
        ..Default::default()
    };
    cells[2 * usize::from(cols) + 5] = CellRecord {
        glyph: GlyphRef::Blank,
        width: 0,
        ..Default::default()
    };
    let clusters = ClusterTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        ..Default::default()
    };
    let snap = TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 3,
            buffer_epoch: 1,
            commit_seq: 1,
            ..Default::default()
        },
        scroll: ScrollLineage::default(),
        rows,
        cols,
        cursor_row: 0,
        cursor_col: 0,
        cursor_visible: true,
        cells: &cells,
        clusters: &clusters,
        layout: &layout,
    };

    session
        .sync_snapshot_with_font(&snap, |ch| match ch {
            '雪' => Some((&WIDE_DIAG, true)),
            _ => None,
        })
        .expect("sync with font");
    session
        .install_plan(living_type_plan())
        .expect("living type");
    assert_eq!(session.all_active_leases().len(), 1);
    assert_eq!(session.all_active_leases()[0].col_start, 4);
    assert_eq!(session.all_active_leases()[0].col_end, 6);
    session.step_ns(16_000_000);
    let fx = session.capture(CaptureKind::WholeWithFx, &snap, &[], None);
    assert!(fx.iter().any(
        |c| matches!(c.glyph, GlyphRef::Scalar(ch) if ('\u{2801}'..='\u{28ff}').contains(&ch))
    ));
}

#[test]
fn blizzard_410_tick_composed_cells_preserve_snowman_nose_scarf_and_white_torso() {
    use backmux_weather::{EnvironmentReport, SnowSeverity};
    use fluitty_scene_api::PlayableBounds;
    use std::collections::BTreeSet;

    let (cols, rows) = (100u16, 30u16);
    let mut session = make_session(cols, rows);
    session.set_ground_bounds(Some(PlayableBounds {
        row_start: 1,
        row_end: 29,
        col_start: 0,
        col_end: 100,
    }));
    session.apply_environment_report(&EnvironmentReport {
        snow_severity: SnowSeverity::Blizzard,
        wind_x: 0.85,
        ambient_c: -4.0,
        ..EnvironmentReport::default()
    });
    session.spawn_snowman(0.7);
    let base_cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];

    for tick in 1..=410u32 {
        session.step_ns(16_000_000);
        if tick < 20 {
            continue;
        }
        session.flush_canvas();
        let composed = session.compose_cells(Some(1), rows, cols, &base_cells, &[], None);
        let mut scarf_rows = BTreeSet::new();
        let mut nose_rows = BTreeSet::new();
        let mut white_cells = 0usize;

        for r in 22u16..29u16 {
            for c in 69u16..72u16 {
                let cell = &composed[usize::from(r) * usize::from(cols) + usize::from(c)];
                if !matches!(cell.glyph, GlyphRef::Scalar(ch) if ('\u{2801}'..='\u{28ff}').contains(&ch))
                {
                    continue;
                }
                let [red, green, blue] = cell.fg.rgb;
                if red >= 190 && green <= 95 && blue <= 75 {
                    scarf_rows.insert(r);
                } else if red >= 220 && green >= 100 && blue < 80 {
                    nose_rows.insert(r);
                } else if red >= 170
                    && green >= 170
                    && blue >= 170
                    && red.max(green).max(blue) - red.min(green).min(blue) <= 45
                {
                    white_cells += 1;
                }
            }
        }

        assert_eq!(
            scarf_rows.len(),
            1,
            "tick {tick} ({}ms): expected 1 scarf row, got {scarf_rows:?}",
            tick * 16
        );
        let scarf_min = *scarf_rows.iter().next().unwrap();
        let scarf_max = *scarf_rows.iter().next_back().unwrap();
        assert!(
            scarf_max < 25,
            "tick {tick} ({}ms): scarf row {scarf_max} must be < 25",
            tick * 16
        );
        assert!(
            !nose_rows.is_empty(),
            "tick {tick} ({}ms): nose washed out on cols 69..72 (scarf_rows={scarf_rows:?}, white={white_cells})",
            tick * 16
        );
        let nose_max = *nose_rows.iter().next_back().unwrap();
        assert!(
            nose_max < scarf_min,
            "tick {tick} ({}ms): nose row {nose_max} must be strictly above scarf row {scarf_min}",
            tick * 16
        );
        assert!(
            white_cells >= 9,
            "tick {tick} ({}ms): expected >= 9 white torso/head cells in cols 69..72 rows 22..29, got {white_cells}",
            tick * 16
        );
    }
}
