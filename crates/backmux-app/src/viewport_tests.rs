use super::*;

#[test]
fn v05_four_normative_table_examples_and_padding_hits() {
    // Example 1: 160x50 source in 80x24 pane, pinned (0, 0).
    // Show columns 0-79 and rows 26-49. Source (0, 49) appears at pane (0, 23).
    let ex1 = ViewportMap::compute(160, 50, 80, 24, 0, 0);
    assert_eq!(ex1.visible_cols, 80);
    assert_eq!(ex1.visible_rows, 24);
    assert_eq!(ex1.max_x, 80);
    assert_eq!(ex1.max_y, 26);
    assert_eq!((ex1.src_x, ex1.src_y), (0, 26));
    assert_eq!((ex1.dst_x, ex1.dst_y), (0, 0));
    assert_eq!(ex1.source_to_pane(0, 49), Some((0, 23)));
    assert_eq!(ex1.pane_to_mouse_cell(0, 23), Some((0, 49)));
    assert_eq!(ex1.pane_to_mouse_cell(79, 0), Some((79, 26)));

    // Example 2: 160x50 source in 80x24 pane, pan right 30 and up 10.
    // Show columns 30-109 and rows 16-39. Pane (4, 3) maps to (34, 19).
    let ex2 = ViewportMap::compute(160, 50, 80, 24, 30, 10);
    assert_eq!((ex2.src_x, ex2.src_y), (30, 16));
    assert_eq!((ex2.dst_x, ex2.dst_y), (0, 0));
    assert_eq!(ex2.pane_to_mouse_cell(0, 0), Some((30, 16)));
    assert_eq!(ex2.pane_to_mouse_cell(79, 23), Some((109, 39)));
    assert_eq!(ex2.pane_to_mouse_cell(4, 3), Some((34, 19)));
    assert_eq!(ex2.source_to_pane(34, 19), Some((4, 3)));
    // Panned-out cells (e.g. bottom prompt row 49) have no visible pane cell.
    assert_eq!(ex2.source_to_pane(0, 49), None);

    // Example 3: 60x12 source in 80x24 pane, pinned (0, 0).
    // Show source at (0, 12). Top 12 rows and right 20 columns are padding.
    let ex3 = ViewportMap::compute(60, 12, 80, 24, 0, 0);
    assert_eq!((ex3.visible_cols, ex3.visible_rows), (60, 12));
    assert_eq!((ex3.max_x, ex3.max_y), (0, 0));
    assert_eq!((ex3.src_x, ex3.src_y), (0, 0));
    assert_eq!((ex3.dst_x, ex3.dst_y), (0, 12));
    assert_eq!(ex3.pane_to_mouse_cell(0, 12), Some((0, 0)));
    assert_eq!(ex3.pane_to_mouse_cell(59, 23), Some((59, 11)));
    // Top 12 padding rows (0..12) and right 20 padding cols (60..80) return NO app coordinate.
    for r in 0..12 {
        for c in 0..80 {
            assert_eq!(ex3.pane_to_mouse_cell(c, r), None, "top padding ({c},{r}) must reject hit");
        }
    }
    for r in 0..24 {
        for c in 60..80 {
            assert_eq!(ex3.pane_to_mouse_cell(c, r), None, "right padding ({c},{r}) must reject hit");
        }
    }

    // Example 4: 160x12 source in 80x24 pane, pinned (0, 0).
    // Only horizontal overflow (maxX = 80). Bottom alignment (dstY = 12) still applies.
    let ex4 = ViewportMap::compute(160, 12, 80, 24, 0, 0);
    assert_eq!((ex4.visible_cols, ex4.visible_rows), (80, 12));
    assert_eq!((ex4.max_x, ex4.max_y), (80, 0));
    assert_eq!((ex4.src_x, ex4.src_y), (0, 0));
    assert_eq!((ex4.dst_x, ex4.dst_y), (0, 12));
    assert_eq!(ex4.pane_to_mouse_cell(0, 11), None);
    assert_eq!(ex4.pane_to_mouse_cell(0, 12), Some((0, 0)));
    assert_eq!(ex4.pane_to_mouse_cell(79, 23), Some((79, 11)));
}

#[test]
fn v05_pan_to_every_edge_clamps_and_reveals_cursor_minimally() {
    // Pan past max bounds clamps cleanly to all 4 corners.
    let top_right = ViewportMap::compute(160, 50, 80, 24, 999, 999);
    assert_eq!((top_right.src_x, top_right.src_y), (80, 0));
    assert_eq!(top_right.pane_to_mouse_cell(79, 0), Some((159, 0)));

    let mut pan_r = 0u16;
    let mut pan_u = 0u16;
    // Cursor at (0, 49) is already visible at lower-left -> 0 pan movement.
    reveal_cursor_minimal_pan((160, 50), (80, 24), (0, 49), (&mut pan_r, &mut pan_u));
    assert_eq!((pan_r, pan_u), (0, 0));

    // Editor moves cursor to (85, 20): minimal pan moves src_x from 0 to 6 (85 - 80 + 1)
    // and src_y from 26 up to 20 (pan_up = 26 - 20 = 6).
    reveal_cursor_minimal_pan((160, 50), (80, 24), (85, 20), (&mut pan_r, &mut pan_u));
    assert_eq!((pan_r, pan_u), (6, 6));
    let vp = ViewportMap::compute(160, 50, 80, 24, pan_r, pan_u);
    assert_eq!(vp.source_to_pane(85, 20), Some((79, 0)));
}

#[test]
fn v05_wide_glyph_crop_guard_and_continuation_resolution() {
    // Source row has a 2-column glyph 雪 at cols (10, 11) and another at (89, 90).
    let width_at = |col: u16, _row: u16| -> u8 {
        match col {
            10 | 89 => 2,
            11 | 90 => 0,
            _ => 1,
        }
    };
    // Panned to src_x = 11..91 (width 80): col 11 is a dangling right half (rel_col=0, w=0)
    // and col 89..90 is fully inside (rel_col=78..79).
    let vp = ViewportMap::compute(160, 24, 80, 24, 11, 0);
    assert!(is_cropped_wide_cell(0, vp.visible_cols, width_at(11, 0)));
    assert!(!is_cropped_wide_cell(78, vp.visible_cols, width_at(89, 0)));
    assert!(!is_cropped_wide_cell(79, vp.visible_cols, width_at(90, 0)));

    // Panned to src_x = 10..90 (width 80): col 89 is at rel_col=79 with width=2 -> cropped!
    let vp2 = ViewportMap::compute(160, 24, 80, 24, 10, 0);
    assert!(!is_cropped_wide_cell(0, vp2.visible_cols, width_at(10, 0)));
    assert!(is_cropped_wide_cell(79, vp2.visible_cols, width_at(89, 0)));

    // Inside uncropped cluster (10, 11): mouse preserves exact col 11; selection resolves 11 -> 10.
    assert_eq!(vp2.pane_to_mouse_cell(1, 0), Some((11, 0)));
    assert_eq!(vp2.pane_to_selection_cell(1, 0, width_at), Some((10, 0)));
}

#[test]
fn v05_transient_scrollbar_thumb_math_and_drag_inversion() {
    // Zero-length track or non-overflowing source omits thumb.
    assert_eq!(ScrollbarThumb::compute(0, 24, 50, 26), None);
    assert_eq!(ScrollbarThumb::compute(24, 24, 24, 0), None);
    assert_eq!(ScrollbarThumb::compute(24, 24, 12, 0), None);

    // 50-row source in 24-row track (T=24, V=24, S=50):
    // thumb = clamp(round(24 * 24 / 50), 1, 24) = round(11.52) = 12.
    // Pinned at lower-left -> src_y = 26 = S - V -> offset = T - thumb = 12 (bottom!).
    let pinned = ScrollbarThumb::compute(24, 24, 50, 26).unwrap();
    assert_eq!(pinned.thumb, 12);
    assert_eq!(pinned.offset, 12);
    assert_eq!(pinned.offset + pinned.thumb, 24);

    // Panned to top (src_y = 0) -> offset = 0.
    let top = ScrollbarThumb::compute(24, 24, 50, 0).unwrap();
    assert_eq!(top.offset, 0);

    // Drag inversion: offset 0 -> origin 0; offset 12 -> origin 26; mid offset 6 -> origin 13.
    assert_eq!(ScrollbarThumb::drag_offset_to_origin(24, 24, 50, 0), Some(0));
    assert_eq!(ScrollbarThumb::drag_offset_to_origin(24, 24, 50, 12), Some(26));
    assert_eq!(ScrollbarThumb::drag_offset_to_origin(24, 24, 50, 6), Some(13));
}

#[test]
fn v06_zoom_keep_vs_fit_and_hermite_midflight_reversal_continuity() {
    let tile = ZoomRect { r0: 1, c0: 51, r1: 29, c1: 101 }; // 50x28
    let full = ZoomRect { r0: 1, c0: 0, r1: 29, c1: 101 };  // 101x28

    // 1. ZoomKeepResolution: 0 proposals during expand, settle, or restore.
    let mut keep = BmZoomMotion::new(ZoomPolicy::KeepResolution);
    keep.begin("pane-a", tile, full, 1000, 600.0);
    assert!(keep.is_active());
    assert_eq!(keep.take_settled_fit(50, 28), None);
    assert!(keep.sample(1300).is_some());
    assert_eq!(keep.take_settled_fit(50, 28), None);
    assert_eq!(keep.sample(1600), None);
    assert!(!keep.is_active());
    assert_eq!(keep.take_settled_fit(50, 28), None);

    // 2. ZoomFitApplication completed expand: 0 intermediate proposals, 1 final proposal on settle.
    let mut fit = BmZoomMotion::new(ZoomPolicy::FitApplication);
    fit.begin("pane-a", tile, full, 1000, 600.0);
    for t in [1000, 1150, 1300, 1450, 1599] {
        assert!(fit.sample(t).is_some());
        assert_eq!(fit.take_settled_fit(50, 28), None, "no proposal while animating at t={t}");
    }
    assert_eq!(fit.sample(1600), None);
    assert_eq!(fit.take_settled_fit(50, 28), Some((101, 28)));
    // Second poll after consuming settled fit issues nothing.
    assert_eq!(fit.take_settled_fit(101, 28), None);

    // 3. Interrupted mid-flight reversal (V06): expand 50->101, reverse halfway at t=1300 back to 50.
    // Must preserve C0 pose & C1 velocity AND emit ZERO proposals even on settle!
    let mut rev = BmZoomMotion::new(ZoomPolicy::FitApplication);
    rev.begin("pane-a", tile, full, 1000, 600.0);
    let (pos_before, vel_before) = rev.sample_f64(1300);
    // At halfway (u=0.5), c0 = 25.5 and velocity is strictly negative (moving left).
    assert!((pos_before[1] - 25.5).abs() < 1e-9);
    assert!(vel_before[1] < -0.1);

    // Reverse halfway back to `tile` (50x28)!
    rev.begin("pane-a", full, tile, 1300, 600.0);
    let (pos_after, vel_after) = rev.sample_f64(1300);
    for i in 0..4 {
        assert!((pos_before[i] - pos_after[i]).abs() < 1e-9, "C0 jump on axis {i}");
        assert!((vel_before[i] - vel_after[i]).abs() < 1e-9, "C1 velocity jump on axis {i}");
    }
    assert_eq!(rev.take_settled_fit(50, 28), None);
    assert!(rev.sample(1600).is_some());
    assert_eq!(rev.take_settled_fit(50, 28), None);
    assert_eq!(rev.sample(1900), None);
    // Settled back at original 50x28 -> interrupted uncommitted fit issues ZERO proposals!
    assert_eq!(rev.take_settled_fit(50, 28), None);
}
