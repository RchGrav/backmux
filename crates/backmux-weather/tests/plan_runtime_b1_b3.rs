//! End-to-end public API tests for `B1` (`weather_memory_plan`) and `B3` (`living_type_plan`)
//! executing through `HostEngineSession` with zero private loops in the host.

use backmux_weather::{living_type_plan, weather_memory_plan};
use fluitty_host_adapter::HostEngineSession;
use fluitty_scene_api::{
    CaptureKind, CellRecord, ClipTransform, ClusterTable, ColorSpec, ComposedCellFrame, DamageRun,
    GlyphRef, LayoutRevision, Osc8LinkTable, OutputProgress, ParamValue, ProtectedLayerKind,
    ProtectedLayerPayload, ProtectedRegion, ScrollLineage, SemanticFlags, SemanticOp,
    SourceRevision, TerminalModeWant, TerminalSnapshotView, ViewProfile, WorldConfig,
};

fn build_text_grid(rows: u16, cols: u16, text_row: u16, text: &str) -> Vec<CellRecord> {
    let mut cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    for (i, ch) in text.chars().enumerate() {
        let col = 4 + i as u16;
        if col < cols {
            let idx = usize::from(text_row) * usize::from(cols) + usize::from(col);
            cells[idx].glyph = GlyphRef::Scalar(ch);
            cells[idx].width = 1;
            cells[idx].semantic = SemanticFlags(SemanticFlags::TEXT_GLYPH);
            cells[idx].fg = ColorSpec::truecolor(230, 238, 248);
        }
    }
    cells
}

fn contains_braille_fx(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    text.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c))
}

fn ack_slice(session: &mut HostEngineSession, batch_id: u64, len: usize) {
    let ep = session.output().profile().endpoint_id;
    let epoch = session.output().profile().epoch;
    session
        .output_mut()
        .on_output_progress(OutputProgress::WriteAccepted {
            endpoint_id: ep,
            epoch,
            batch_id,
            bytes_written: len,
            batch_complete: true,
        });
}

#[test]
fn b1_weather_memory_plan_executes_renders_braille_settles_on_text_wakes_and_sleeps() {
    let (cols, rows) = (40u16, 14u16);
    let mut session = HostEngineSession::new(
        1,
        ViewProfile {
            cols,
            rows,
            endpoint_id: 1,
            epoch: 1,
            ..Default::default()
        },
        WorldConfig {
            settle_dwell_ms: 48,
            ..Default::default()
        },
    )
    .expect("session");

    let text_row = 8u16;
    let cells = build_text_grid(rows, cols, text_row, "BACKMUX_LIVE_LINE");
    let mut bar_cells = vec![CellRecord::default(); usize::from(cols)];
    for (i, ch) in "STATUS_BAR".chars().enumerate() {
        bar_cells[i].glyph = GlyphRef::Scalar(ch);
        bar_cells[i].semantic = SemanticFlags(SemanticFlags::PROTECTED_CHROME);
    }
    let clusters = ClusterTable::new();
    let links = Osc8LinkTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        ..Default::default()
    };
    let source = SourceRevision {
        pane_id: 7,
        buffer_epoch: 1,
        commit_seq: 1,
        ..Default::default()
    };
    let snap = TerminalSnapshotView {
        source,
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
    let bar = ProtectedLayerPayload {
        region: ProtectedRegion {
            kind: ProtectedLayerKind::BottomBar,
            z_order: 100,
            row_start: rows - 1,
            row_end: rows,
            col_start: 0,
            col_end: cols,
        },
        clip: ClipTransform {
            offset_row: i32::from(rows - 1),
            offset_col: 0,
            clip_row_start: rows - 1,
            clip_row_end: rows,
            clip_col_start: 0,
            clip_col_end: cols,
        },
        local_rows: 1,
        local_cols: cols,
        cells: &bar_cells,
        opaque_mask: &[],
        clusters: &clusters,
        links: &links,
    };

    // Install weather_memory_plan() directly — zero manual particle spawning or private loops.
    session.sync_snapshot(&snap).expect("sync snapshot");
    let snow_id = session
        .install_plan(weather_memory_plan())
        .expect("install weather plan");
    assert_eq!(session.next_deadline_ns(), Some(16_000_000));

    let modes = TerminalModeWant::default();
    let mut saw_braille_wire = false;
    for rev in 1..=35u64 {
        assert_eq!(session.step_ns(16_000_000), 1);
        let frame = ComposedCellFrame {
            revision: rev,
            rows,
            cols,
            cells: &cells,
            clusters: &clusters,
            links: &links,
            row_lineage: &[],
            protected_layers: &[bar],
        };
        let slice = session
            .present_composed(&frame, Some(&[]), &modes)
            .expect("present composed");
        if contains_braille_fx(slice.bytes) {
            saw_braille_wire = true;
        }
        let (bid, blen) = (slice.batch_id, slice.bytes.len());
        if blen > 0 {
            ack_slice(&mut session, bid, blen);
        }
    }
    assert!(
        saw_braille_wire,
        "weather_memory_plan must emit live Braille snow"
    );
    assert!(session.world().ledger().verify_closure());

    // Live text glyphs and protected bottom bar remain 100% preserved (`C07`).
    let with_fx = session.capture(CaptureKind::WholeWithFx, &snap, &[bar], None);
    let text_start = usize::from(text_row) * usize::from(cols) + 4;
    assert_eq!(with_fx[text_start].glyph, GlyphRef::Scalar('B'));
    let bar_start = usize::from(rows - 1) * usize::from(cols);
    assert_eq!(with_fx[bar_start].glyph, GlyphRef::Scalar('S'));

    // Stop snowfall via public param edit; existing snow settles to 0 wakes (`P01`).
    session
        .set_plan_param(snow_id, "snow_emit", "rate_per_sec", ParamValue::Float(0.0))
        .expect("stop snowfall");
    for _ in 0..400 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert_eq!(session.next_deadline_ns(), None);
    assert!(session.world().telemetry().dormant_bodies > 0);

    // Mutating the support text row wakes settled snow on that row and re-settles to None.
    let wake_run = DamageRun::new(text_row, 4, 20, rows, cols).expect("run");
    session.feed_semantic_ops(&[SemanticOp::WriteRun {
        revision: source,
        run: wake_run,
        payload: None,
    }]);
    assert!(session.next_deadline_ns().is_some());
    for _ in 0..400 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert_eq!(session.next_deadline_ns(), None);
    assert!(session.world().ledger().verify_closure());
}

#[test]
fn b3_living_type_plan_leases_swirls_preserves_concurrent_pty_edits_and_hands_off_to_none() {
    let (cols, rows) = (36u16, 12u16);
    let mut session = HostEngineSession::new(
        2,
        ViewProfile {
            cols,
            rows,
            endpoint_id: 2,
            epoch: 1,
            ..Default::default()
        },
        WorldConfig::default(),
    )
    .expect("session");

    let mut cells = build_text_grid(rows, cols, 4, "ORIGINAL");
    let clusters = ClusterTable::new();
    let links = Osc8LinkTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        ..Default::default()
    };
    let source = SourceRevision {
        pane_id: 9,
        buffer_epoch: 1,
        commit_seq: 1,
        ..Default::default()
    };
    let snap = TerminalSnapshotView {
        source,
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

    // Sync snapshot + install living_type_plan() — automatic lease + deadline activated.
    session.sync_snapshot(&snap).expect("sync");
    let _morph = session
        .install_plan(living_type_plan())
        .expect("install living_type_plan");
    assert_eq!(session.all_active_leases().len(), 1);
    assert_eq!(session.next_deadline_ns(), Some(16_000_000));

    // Mid-flight (~200ms): strokes swirl in Braille while underlying PTY updates to "UPDATED!".
    let modes = TerminalModeWant::default();
    for _ in 0..12 {
        assert_eq!(session.step_ns(16_000_000), 1);
    }
    cells = build_text_grid(rows, cols, 4, "UPDATED!");
    let mid_frame = ComposedCellFrame {
        revision: 1,
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &[],
    };
    let mid_slice = session
        .present_composed(&mid_frame, Some(&[]), &modes)
        .expect("present mid-flight");
    assert!(
        contains_braille_fx(mid_slice.bytes),
        "living_type_plan must emit swirling Braille strokes while detached"
    );
    let (bid, blen) = (mid_slice.batch_id, mid_slice.bytes.len());
    ack_slice(&mut session, bid, blen);

    // Advance past return_ms (600ms) -> NativeHandoff atomically releases lease & sleeps (`C08`/`P01`).
    for _ in 0..40 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    assert!(session.all_active_leases().is_empty());
    assert_eq!(session.next_deadline_ns(), None);

    // Final present restores concurrent PTY edit ("UPDATED!") byte-exact with zero Braille artifacts.
    let final_frame = ComposedCellFrame {
        revision: 2,
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &[],
    };
    let final_slice = session
        .present_composed(&final_frame, Some(&[]), &modes)
        .expect("present handoff");
    let final_str = String::from_utf8_lossy(final_slice.bytes);
    assert!(
        final_str.contains("UPDATED!"),
        "NativeHandoff must atomically restore concurrent PTY glyphs, got: {final_str:?}"
    );
    assert!(
        !contains_braille_fx(final_slice.bytes),
        "zero Braille remnants allowed after NativeHandoff"
    );
}
