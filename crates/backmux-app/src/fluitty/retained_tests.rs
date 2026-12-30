use super::*;

unsafe extern "C" fn marks(_: u32) -> *const u32 {
    std::ptr::null()
}

#[test]
fn view_span_frame_label_and_moving_help_share_committed_geometry() {
    let blank = BackmuxCell {
        width: 1,
        ..Default::default()
    };
    let mut tty = [blank; 24];
    tty[8].ch = 'a' as u32;
    let damage = [
        RowDamage { first: 0, end: 0 },
        RowDamage { first: 0, end: 1 },
        RowDamage { first: 0, end: 0 },
    ];
    let mut source = Source {
        id: 7,
        generation: 1,
        base: 0,
        row: 1,
        col: 0,
        rows: 3,
        cols: 8,
        height: 3,
        width: 8,
        pan_up: 0,
        pan_right: 0,
        alternate: false,
        cells: tty.as_ptr(),
        damage: damage.as_ptr(),
    };
    let edge = Edge {
        top: 0,
        left: -1,
        bottom: 4,
        right: 8,
        heavy: true,
    };
    let mut grid = Grid::default();
    let submit = |g: &mut Grid, src: &Source, help: usize| {
        let mut image = [blank; 32];
        let mut tags = [0; 32];
        let mut indices = [0; 32];
        for i in 0..8 {
            tags[i] = 2;
            indices[i] = i as u32;
            image[i].fg = [11, 22, 33];
            image[i].ch = '━' as u32;
        }
        image[4].ch = 'A' as u32;
        image[4].fg = [77, 88, 99];
        tags[4] = 16;
        tags[help] = 4;
        image[help].ch = '?' as u32;
        indices[8] = help as u32;
        let paint = Paint {
            indices: indices.as_mut_ptr(),
            tags: tags.as_mut_ptr(),
            count: 9,
            capacity: 32,
            values: image.as_mut_ptr(),
        };
        let display = Display {
            sources: src,
            count: 1,
            edges: &edge,
            edge_count: 1,
            paint: &paint,
            snapshot: false,
            shown: std::ptr::null_mut(),
        };
        g.project_display(
            Frame {
                raw: &image,
                mask: &tags.map(|t| t != 0),
                roles: &[],
                rows: 4,
                cols: 8,
                marks,
                display: Some(&display),
            },
            false,
            None,
        )
        .unwrap();
    };
    submit(&mut grid, &source, 9);
    assert_eq!(grid.cells[16].glyph, GlyphRef::Scalar('a'));
    assert_eq!(grid.chrome[0].glyph, GlyphRef::Scalar('━'));
    assert_eq!(grid.chrome[0].fg.rgb, [11, 22, 33]);
    assert_eq!(grid.chrome[4].glyph, GlyphRef::Scalar('A'));
    assert_eq!(grid.chrome[4].fg.rgb, [77, 88, 99]);
    let desk = grid.desktop.as_mut().unwrap();
    let help = desk.layers[&Key::Widget(4, 0)].layer.surface();
    assert_eq!(
        desk.graph
            .inspect_at_point(CellPoint::new(0, 4))
            .selected_action
            .map(|a| a.action),
        Some(HitActionId(16))
    );
    assert_eq!(
        desk.graph
            .route_pointer(9, PointerPhase::Down, CellPoint::new(1, 1))
            .unwrap()
            .surface,
        help
    );
    let session = desk.layers[&Key::Pane(7)].layer.session();
    let unchanged = desk.graph.committed_session_row_arc(session, 0).unwrap();
    let edited = desk.graph.committed_session_row_arc(session, 1).unwrap();
    let pane = desk.layers[&Key::Pane(7)].layer.surface();
    desk.graph.set_focused_surface(Some(pane));
    submit(&mut grid, &source, 13);
    let d = grid.desktop.as_mut().unwrap();
    assert_eq!(
        d.graph.inspect_at_point(CellPoint::new(1, 5)).visible_owner,
        Some(help)
    );
    assert_eq!(
        d.graph.inspect_at_point(CellPoint::new(1, 1)).visible_owner,
        Some(pane)
    );
    assert_eq!(
        d.graph
            .route_pointer(9, PointerPhase::Up, CellPoint::new(1, 1))
            .unwrap()
            .surface,
        help
    );
    tty[8].ch = 'b' as u32;
    source.cells = tty.as_ptr();
    source.base = 1;
    source.generation = 2;
    submit(&mut grid, &source, 13);
    let graph = &grid.desktop.as_ref().unwrap().graph;
    assert!(std::sync::Arc::ptr_eq(
        &unchanged,
        &graph.committed_session_row_arc(session, 0).unwrap()
    ));
    assert!(!std::sync::Arc::ptr_eq(
        &edited,
        &graph.committed_session_row_arc(session, 1).unwrap()
    ));
    assert_eq!(grid.cells[16].glyph, GlyphRef::Scalar('b'));
    assert_eq!(
        grid.runs,
        [DamageRun {
            row: 2,
            col_start: 0,
            col_end: 1
        }]
    );
    submit(&mut grid, &source, 13);
    assert!(grid.runs.is_empty());
}

// A cluster read requires a call back to the host. Reject any attempted
// conversion during camera movement, even if the pixels would compare equal.
#[test]
fn zoom_moves_a_second_view_without_recapturing_its_session() {
    unsafe extern "C" fn unavailable(_: u32) -> *const u32 {
        std::ptr::null()
    }
    unsafe extern "C" fn accent(_: u32) -> *const u32 {
        static DATA: [u32; 2] = [0x301, 0];
        DATA.as_ptr()
    }
    let cells = [BackmuxCell {
        ch: 'e' as u32,
        width: 1,
        marks: 1,
        ..Default::default()
    }; 40];
    let mut source = Source {
        id: 37,
        generation: 22,
        base: 0,
        row: 1,
        col: 0,
        rows: 3,
        cols: 4,
        height: 5,
        width: 8,
        pan_up: 0,
        pan_right: 0,
        alternate: false,
        cells: cells.as_ptr(),
        damage: std::ptr::null(),
    };
    let mut desk = Desktop::new(6, 10).unwrap();
    desk.revision = 1;
    desk.pane(&source, 0, accent).unwrap();
    desk.graph.commit(1);
    let session = desk.layers[&Key::Pane(37)].layer.session();
    for i in 2..=5 {
        desk.revision = i;
        source.col = 0;
        source.rows = 3;
        desk.pane(&source, 0, unavailable).unwrap();
        source.col = i as i32;
        source.rows = i as i32;
        desk.pane(&source, 1, unavailable).unwrap();
        let report = desk.graph.commit(i);
        assert_eq!(report.telemetry.pty_resize_requests, 0);
        let hit = desk.graph.inspect_at_point(CellPoint::new(1, i as i32));
        assert_eq!(
            hit.visible_owner,
            Some(desk.layers[&Key::Zoom(37)].layer.surface())
        );
        let loc = hit.source_range.unwrap();
        assert_eq!(
            (loc.session, loc.source_row, loc.source_col),
            (session, 5 - i as u16, 0)
        );
    }
    desk.retire(Key::Pane(37)).unwrap();
    desk.graph.commit(6);
    assert!(desk.graph.committed_session_row_arc(session, 0).is_none());
    assert!(desk
        .graph
        .inspect_at_point(CellPoint::new(1, 5))
        .visible_owner
        .is_none());
    assert!(desk.layers.is_empty());
}

#[test]
fn focus_toggle_reuses_split_stroke_ids_in_place_and_trims_removed_frames() {
    let mut desk = Desktop::new(12, 24).unwrap();
    let style = StrokeStyle {
        fg: ColorSpec::truecolor(90, 120, 160),
        bg: None,
        attrs: CellAttrs::default(),
        priority: 0,
    };
    let e_a = Edge {
        top: 0,
        left: 0,
        bottom: 11,
        right: 11,
        heavy: true,
    };
    let e_b = Edge {
        top: 0,
        left: 11,
        bottom: 11,
        right: 23,
        heavy: false,
    };
    desk.splits(&[e_a, e_b], Some(style), vec![vec![], vec![]])
        .unwrap();
    assert_eq!(desk.strokes.len(), 2);
    let initial_ids = desk.strokes.clone();

    // Flipping focus (`heavy` swapped) updates frames in place without reallocating StrokeIds.
    let e_a2 = Edge { heavy: false, ..e_a };
    let e_b2 = Edge { heavy: true, ..e_b };
    desk.splits(&[e_a2, e_b2], Some(style), vec![vec![], vec![]])
        .unwrap();
    assert_eq!(desk.strokes, initial_ids);

    // Closing one pane trims only the trailing StrokeId while retaining the surviving one.
    desk.splits(&[e_a2], Some(style), vec![vec![]]).unwrap();
    assert_eq!(desk.strokes, vec![initial_ids[0]]);
}
