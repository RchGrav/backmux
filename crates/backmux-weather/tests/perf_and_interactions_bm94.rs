//! `BM-122` performance-hotspot regression tests & `BM-123` `100x30` screenshot / interaction
//! verification tests (`regal_fleet@DESKTOP-S529G96` live Linux `perf` + `100x30` findings).
use backmux_weather::weather_memory_plan;
use backmux_weather::EffectControls;
use fluitty_core::DEFAULT_SOLID_MATERIAL as MATERIAL_SNOW;
use fluitty_host_adapter::{HostEngineSession, PointerGrabOutcome};
use fluitty_render::DamageSet;
use fluitty_scene_api::{
    CellRecord, ClipTransform, ClusterTable, ComposedCellFrame, DamageRun, GlyphRef,
    LayoutRevision, Osc8LinkTable, OutputProgress, ParamValue, PerformancePolicy, PointerPhase,
    PointerSample, ProtectedLayerKind, ProtectedLayerPayload, ProtectedRegion, ScrollLineage,
    ScrollMoveRect, SemanticFlags, SemanticOp, SourceRevision, TerminalModeWant,
    TerminalSnapshotView, ViewProfile, WorldConfig,
};

fn make_session(cols: u16, rows: u16) -> HostEngineSession {
    let profile = ViewProfile {
        cols,
        rows,
        endpoint_id: 94,
        epoch: 1,
        ..Default::default()
    };
    let config = WorldConfig {
        world_seed: 0x0094_1223,
        policy: PerformancePolicy::Auto,
        ..Default::default()
    };
    HostEngineSession::new(1, profile, config).expect("session")
}

fn stamp_text(cells: &mut [CellRecord], cols: u16, row: u16, start_col: u16, text: &str) {
    for (i, ch) in text.chars().enumerate() {
        let col = start_col + i as u16;
        let idx = usize::from(row) * usize::from(cols) + usize::from(col);
        if let Some(c) = cells.get_mut(idx) {
            c.glyph = GlyphRef::Scalar(ch);
            c.semantic = SemanticFlags(SemanticFlags::TEXT_GLYPH);
        }
    }
}

#[test]
fn bm122_bitset_damage_and_single_flush_252x70_coalescing() {
    // 1. Bitset DamageSet coalesces adjacent/overlapping cells and expands wide-glyph pairs.
    let mut dmg = DamageSet::new(70, 252);
    for c in [5u16, 6, 7, 100, 101, 63, 64] {
        dmg.add_cell(12, c);
    }
    let runs = dmg.runs();
    assert_eq!(runs.len(), 3);
    assert_eq!((runs[0].col_start, runs[0].col_end), (5, 8));
    assert_eq!((runs[1].col_start, runs[1].col_end), (63, 65));
    assert_eq!((runs[2].col_start, runs[2].col_end), (100, 102));

    let mut wide_row = vec![CellRecord::default(); 252];
    wide_row[10].width = 2;
    wide_row[11].width = 0;
    let mut dmg_w = DamageSet::new(1, 252);
    dmg_w.add_cell(0, 11);
    dmg_w.expand_for_wide_cells(&wide_row, &wide_row);
    let expanded = dmg_w.runs();
    assert_eq!(expanded.len(), 1);
    assert_eq!((expanded[0].col_start, expanded[0].col_end), (10, 12));

    // 2. HostEngineSession coalesces sync + 5x params + ops + pointer + step + present into 1 flush!
    let (cols, rows) = (252u16, 70u16);
    let mut session = make_session(cols, rows);
    let id = session
        .install_plan(weather_memory_plan())
        .expect("install");
    let cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    let clusters = ClusterTable::new();
    let links = Osc8LinkTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        panes: Vec::new(),
        protected_layers: Vec::new(),
    };
    let snap = TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 1,
            buffer_epoch: 1,
            alt_screen: false,
            commit_seq: 1,
            output_seq: 1,
        },
        layout: &layout,
        scroll: ScrollLineage::default(),
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        cursor_row: 0,
        cursor_col: 0,
        cursor_visible: true,
    };

    let flushes_before = session.canvas_flush_count();
    session.sync_snapshot(&snap).expect("sync");
    for rate in [100.0, 140.0, 180.0, 220.0, 240.0] {
        session
            .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(rate))
            .expect("param");
    }
    session.feed_semantic_ops(&[SemanticOp::WriteRun {
        revision: snap.source,
        run: DamageRun::new(5, 2, 20, rows, cols).expect("run"),
        payload: None,
    }]);
    session.handle_pointer_event(false, PointerPhase::Move, 40.0, 15.0);
    assert_eq!(
        session.canvas_flush_count(),
        flushes_before,
        "mutations prior to step/present must NOT eagerly rasterize TileCanvas"
    );

    session.step_ns(16_000_000);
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
        .expect("present");
    let (bid, blen) = (slice.batch_id, slice.bytes.len());
    session
        .output_mut()
        .on_output_progress(OutputProgress::WriteAccepted {
            endpoint_id: 94,
            epoch: 1,
            batch_id: bid,
            bytes_written: blen,
            batch_complete: true,
        });
    assert_eq!(
        session.canvas_flush_count(),
        flushes_before + 1,
        "full sync + 5x params + ops + pointer + step + present cycle must perform exactly 1 flush"
    );

    // 3. Settled stationary snow emits 0 dirty canvas cells on repeat flush.
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(0.0))
        .expect("stop");
    for _ in 0..800 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    session.flush_canvas();
    assert_eq!(
        session.canvas().dirty_cell_count(),
        0,
        "stationary settled snowpack must emit 0 dirty canvas cells"
    );
}

#[test]
fn bm123_100x30_top_label_cascading_eliminates_empty_vertical_corridor() {
    let (cols, rows) = (100u16, 30u16);
    let mut session = make_session(cols, rows);
    let id = session
        .install_plan(weather_memory_plan())
        .expect("install");

    let mut cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    stamp_text(&mut cells, cols, 3, 10, "TOP_BANNER_LABEL_WIDE_20");
    let clusters = ClusterTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        panes: Vec::new(),
        protected_layers: Vec::new(),
    };
    let snap = TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 1,
            buffer_epoch: 1,
            alt_screen: false,
            commit_seq: 1,
            output_seq: 1,
        },
        layout: &layout,
        scroll: ScrollLineage::default(),
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        cursor_row: 0,
        cursor_col: 0,
        cursor_visible: true,
    };
    session.sync_snapshot(&snap).expect("sync");
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(420.0))
        .expect("heavy snow");

    // Run 5 seconds (312 x 16ms ticks), matching regal_fleet's 100x30 screenshot check.
    let mut corridor_lit_samples = 0usize;
    for _ in 0..312 {
        session.step_ns(16_000_000);
        let mut samples = Vec::new();
        session.world().collect_subpixel_samples(&mut samples);
        corridor_lit_samples += samples
            .iter()
            .filter(|s| {
                let col = (s.x_px / 2) as u16;
                let row = (s.y_px / 4) as u16;
                s.alpha > 0 && (12..28).contains(&col) && (6..29).contains(&row)
            })
            .count();
    }
    // Also verify floor below the top label accumulates settled snow (not blocked forever).
    let floor_below_label = session
        .canvas()
        .view()
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(idx, px)| {
            let x = (*idx % (usize::from(cols) * 2)) as u16;
            let y = (*idx / (usize::from(cols) * 2)) as u16;
            let col = x / 2;
            let row = y / 4;
            px[3] > 0 && (12..28).contains(&col) && row >= 26
        })
        .count();

    assert!(
        corridor_lit_samples > 200,
        "cascading + parallax bypass must populate corridor beneath top label (saw {corridor_lit_samples})"
    );
    assert!(
        floor_below_label > 4,
        "ground floor directly beneath top label must receive cascaded snow (saw {floor_below_label} px)"
    );
}

#[test]
fn bm123_100x30_bottom_bar_ground_bounds_and_braille_snowman_contrast() {
    let (cols, rows) = (100u16, 30u16);
    let mut session = make_session(cols, rows);
    let cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    let bar_cells = vec![CellRecord::default(); usize::from(cols)];
    let bottom_region = ProtectedRegion {
        kind: ProtectedLayerKind::BottomBar,
        z_order: 10,
        row_start: 29,
        row_end: 30,
        col_start: 0,
        col_end: cols,
    };
    let clusters = ClusterTable::new();
    let links = Osc8LinkTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        panes: Vec::new(),
        protected_layers: vec![bottom_region],
    };
    let snap = TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 1,
            buffer_epoch: 1,
            alt_screen: false,
            commit_seq: 1,
            output_seq: 1,
        },
        layout: &layout,
        scroll: ScrollLineage::default(),
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        cursor_row: 0,
        cursor_col: 0,
        cursor_visible: true,
    };
    session.sync_snapshot(&snap).expect("sync");
    assert_eq!(
        session.ground_bounds().row_end,
        29,
        "BottomBar at row 29 must auto-set playable floor above row 29"
    );

    session.spawn_snowman(0.5);
    session.step_ns(16_000_000);
    session.flush_canvas();

    // Verify 0 snow/snowman subpixels spill into BottomBar row 29.
    let mut samples = Vec::new();
    session.world().collect_subpixel_samples(&mut samples);
    let bar_spill = samples
        .iter()
        .filter(|s| s.alpha > 0 && (s.y_px / 4) >= 29)
        .count();
    assert_eq!(bar_spill, 0, "lower snowman must never clip into BottomBar");

    // Verify Braille snowman face/scarf/nose/arms resolve distinctly!
    let protected_payload = [ProtectedLayerPayload {
        region: bottom_region,
        clip: ClipTransform::identity(1, cols),
        local_rows: 1,
        local_cols: cols,
        cells: &bar_cells,
        clusters: &clusters,
        links: &links,
        opaque_mask: &[],
    }];
    let composed = session.compose_cells(Some(1), rows, cols, &cells, &protected_payload, None);

    let mut saw_vivid_scarf = false;
    let mut saw_vivid_nose = false;
    let mut saw_bark_arm = false;
    let mut saw_eye_cutout_cell = false;
    for r in 18..29u16 {
        for c in 42..58u16 {
            let cell = composed[usize::from(r) * usize::from(cols) + usize::from(c)];
            let GlyphRef::Scalar(ch) = cell.glyph else {
                continue;
            };
            if !('\u{2801}'..='\u{28ff}').contains(&ch) {
                continue;
            }
            let [red, green, blue] = cell.fg.rgb;
            if red >= 190 && red > green.saturating_add(80) && green < 100 {
                saw_vivid_scarf = true;
            }
            if red >= 220 && green >= 100 && blue < 80 {
                saw_vivid_nose = true;
            }
            if red >= 150 && green >= 95 && red > blue.saturating_add(70) && red < 215 {
                saw_bark_arm = true;
            }
            if (22..=25).contains(&r) && (48..=52).contains(&c) && ch != '\u{28ff}' {
                saw_eye_cutout_cell = true;
            }
        }
    }
    assert!(saw_vivid_scarf, "crimson-terracotta scarf must stand out");
    assert!(saw_vivid_nose, "vivid orange carrot nose must stand out");
    assert!(saw_bark_arm, "warm bark twig arms must stand out");
    assert!(
        saw_eye_cutout_cell,
        "head cell must preserve negative-space coal-eye cutout"
    );
}

#[test]
fn bm123_y_aware_grab_full_segment_hover_wakes_divider_deflection_and_scroll_lift() {
    let (cols, rows) = (80u16, 24u16);
    let mut session = make_session(cols, rows);
    let id = session
        .install_plan(weather_memory_plan())
        .expect("install");

    // Place a vertical pane divider along col 40.
    let mut cells = vec![CellRecord::default(); usize::from(rows) * usize::from(cols)];
    for r in 0..rows {
        let idx = usize::from(r) * usize::from(cols) + 40;
        cells[idx].glyph = GlyphRef::Scalar('│');
        cells[idx].semantic = SemanticFlags(SemanticFlags::DIVIDER);
    }
    let clusters = ClusterTable::new();
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        panes: Vec::new(),
        protected_layers: Vec::new(),
    };
    let snap = TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 1,
            buffer_epoch: 1,
            alt_screen: false,
            commit_seq: 1,
            output_seq: 1,
        },
        layout: &layout,
        scroll: ScrollLineage::default(),
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
        cursor_row: 0,
        cursor_col: 0,
        cursor_visible: true,
    };
    session.sync_snapshot(&snap).expect("sync");
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(420.0))
        .expect("snow");
    for _ in 0..80 {
        session.step_ns(16_000_000);
    }
    session
        .set_plan_param(id, "snow_emit", "rate_per_sec", ParamValue::Float(0.0))
        .expect("stop");
    for _ in 0..500 {
        if session.next_deadline_ns().is_none() {
            break;
        }
        session.step_ns(16_000_000);
    }
    let settled_before = session.world().pool().settled_count_of(MATERIAL_SNOW);
    assert!(settled_before > 40);

    // 1. Y-aware grab: secondary click high in empty sky (row 2) must NOT scoop floor snow!
    let outcome_sky = session.handle_pointer_event(true, PointerPhase::Down, 20.0, 2.0);
    assert_eq!(outcome_sky, PointerGrabOutcome::ConsumedByEffect);
    assert_eq!(
        session.snowball_count(),
        0,
        "secondary click high in empty sky must NOT scoop floor snow"
    );
    assert_eq!(
        session.world().pool().settled_count_of(MATERIAL_SNOW),
        settled_before
    );

    // 2. Full-segment hover wakes: primary Move returns ForwardToHost AND populates wakes along midpoint.
    let samples = [
        PointerSample {
            button: 0,
            is_secondary: false,
            phase: PointerPhase::Move,
            col: 5.0,
            row: 12.0,
            timestamp_ms: 100,
        },
        PointerSample {
            button: 0,
            is_secondary: false,
            phase: PointerPhase::Move,
            col: 55.0,
            row: 12.0,
            timestamp_ms: 132,
        },
    ];
    assert_eq!(
        session.handle_pointer_event_timed(false, PointerPhase::Move, 5.0, 12.0, 100),
        PointerGrabOutcome::ForwardToHost
    );
    session.feed_pointer_samples(&samples);
    assert!(
        session.world().next_deadline_ns().is_some(),
        "hover wake sweep must activate air wakes without seizing primary mouse"
    );

    // 3. Upward-scroll lift: SemanticOp::Scroll in cols 10..30 lifts snow in cols 10..30
    // while leaving settled snow in distant col 65 untouched.
    let scroll_rect = ScrollMoveRect::from_inclusive_bounds(
        i32::from(rows),
        i32::from(cols),
        false,
        10,
        29,
        6,
        2,
        16,
        0,
        &[],
    )
    .expect("valid scroll rect");
    let active_before_scroll = session.world().pool().active_count();
    session.feed_semantic_ops(&[SemanticOp::Scroll {
        revision: snap.source,
        lineage: ScrollLineage {
            scroll_epoch: 2,
            logical_top_line: 4,
            last_move: Some(scroll_rect),
        },
    }]);
    let active_after_scroll = session.world().pool().active_count();
    assert!(
        active_after_scroll > active_before_scroll,
        "upward scroll over snow columns must lift settled snow ({active_before_scroll} -> {active_after_scroll})"
    );
}
