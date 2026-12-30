use super::*;

#[test]
fn host_scheduler_width_is_independent_of_pacing() {
    use PerformancePolicy::{Auto, Uncapped};
    assert_eq!(scheduler_options(1, None, false), (2, Auto));
    assert_eq!(scheduler_options(12, None, false), (12, Auto));
    assert_eq!(scheduler_options(128, None, false), (32, Auto));
    assert_eq!(scheduler_options(12, None, true), (12, Uncapped));
    assert_eq!(scheduler_options(12, Some("1"), false), (1, Auto));
    assert_eq!(scheduler_options(12, Some("24"), false), (24, Auto));
    assert_eq!(scheduler_options(12, Some("32"), true), (32, Uncapped));
    for invalid in ["", "zero", "0", "33"] {
        assert_eq!(scheduler_options(12, Some(invalid), false), (12, Auto));
    }
}

// A writer is synchronous on the console thread, so parallel tests stay isolated.
thread_local! {
    pub(super) static WIRE: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) unsafe extern "C" fn record_bytes(_: *mut c_void, ptr: *const c_void, n: usize) -> i32 {
    // SAFETY: the presenter lends n bytes to the callback.
    WIRE.with_borrow_mut(|v| {
        v.extend_from_slice(unsafe { std::slice::from_raw_parts(ptr.cast(), n) })
    });
    0
}

unsafe extern "C" fn marks(id: u32) -> *const u32 {
    static ACCENT: [u32; 2] = [0x301, 0];
    if id == 1 {
        ACCENT.as_ptr()
    } else {
        std::ptr::null()
    }
}

#[test]
fn cold_edit_erase_and_invalidate() {
    let mut g = Grid::default();
    let blank = BackmuxCell {
        width: 1,
        ..Default::default()
    };
    let a = [blank; 12];
    g.update(&a, None, 6, marks, &[false; 12]).unwrap();
    assert_eq!(g.runs.len(), 2);
    g.update(&a, Some(&a), 6, marks, &[false; 12]).unwrap();
    assert!(g.runs.is_empty());
    let mut b = a;
    b[0].attrs = 0x80;
    b[4].ch = '界' as u32;
    b[4].width = 2;
    b[5].width = 0;
    b[6].ch = 'e' as u32;
    b[6].marks = 1;
    b[11].bg = [1, 2, 3];
    g.update(&b, Some(&a), 6, marks, &[false; 12]).unwrap();
    let bounds: Vec<_> = g
        .runs
        .iter()
        .map(|r| (r.row, r.col_start, r.col_end))
        .collect();
    assert_eq!(bounds, [(0, 0, 1), (0, 4, 6), (1, 0, 1), (1, 5, 6)]);
    let mut cold = Grid::default();
    cold.update(&b, None, 6, marks, &[false; 12]).unwrap();
    assert_eq!(g.cells, cold.cells);
    assert_eq!(g.clusters, cold.clusters);
    g.update(&a, Some(&b), 6, marks, &[false; 12]).unwrap();
    cold.update(&a, None, 6, marks, &[false; 12]).unwrap();
    assert_eq!(g.cells, cold.cells);
    g.update(&a, None, 4, marks, &[false; 12]).unwrap();
    assert_eq!(g.runs.len(), 3);
    assert!(g.clusters.is_empty());
}

#[test]
fn cluster_churn_cannot_reuse_stale_handles() {
    let mut g = Grid::default();
    let mut prev = None;
    for ch in 'a'..='z' {
        let next = [BackmuxCell {
            width: 1,
            ch: ch as u32,
            marks: 1,
            ..Default::default()
        }];
        g.update(
            &next,
            prev.as_ref().map(|a: &[BackmuxCell; 1]| a.as_slice()),
            1,
            marks,
            &[false],
        )
        .unwrap();
        let GlyphRef::Cluster(h) = g.cells[0].glyph else {
            panic!()
        };
        assert_eq!(g.clusters.get(h).unwrap().base, ch);
        assert!(g.clusters.len() <= 2);
        prev = Some(next);
    }
}

#[test]
fn cold_refresh_keeps_receipts_and_resize_rejects_stale_receipts() {
    check_receipts(false);
}

#[test]
fn reconnect_reuses_session_without_stale_receipts() {
    check_receipts(true);
}

fn check_receipts(reconnect: bool) {
    unsafe extern "C" fn accept(_: *mut c_void, _: *const c_void, _: usize) -> i32 {
        0
    }
    let raw = [BackmuxCell {
        width: 1,
        ..Default::default()
    }; 12];
    let mut handle = std::ptr::null_mut();
    let mut first = std::ptr::null_mut::<c_void>();
    let frames = if reconnect {
        [(1, 1, 2, 6, false), (2, 1, 2, 6, false), (3, 1, 3, 4, true)]
    } else {
        [(1, 1, 2, 6, false), (1, 2, 2, 6, false), (2, 1, 3, 4, true)]
    };
    for (epoch, rev, rows, cols, valid) in frames {
        if reconnect && epoch == 2 {
            // A reconnect changes the endpoint even at unchanged geometry.
            // SAFETY: the first successful call created this exclusive sink.
            let sink = unsafe { &mut *first.cast::<Sink>() };
            sink.presenter.invalidate_endpoint(epoch);
            sink.revision = 0;
        }
        let previous = if valid {
            raw.as_ptr()
        } else {
            std::ptr::null()
        };
        // SAFETY: each input spans the whole synchronous call. The
        // exclusively held handle is released after the final frame.
        let status = unsafe {
            bm_present_frame(
                &mut handle,
                raw.as_ptr(),
                previous,
                [false; 12].as_ptr(),
                [0; 12].as_ptr(),
                [rows, cols, 0, 0].as_ptr(),
                [0; 10].as_ptr(),
                b"".as_ptr(),
                0,
                marks,
                accept,
                std::ptr::null_mut(),
                false,
                std::ptr::null(),
            )
        };
        assert_eq!(status, 0);
        if first.is_null() {
            first = handle;
        }
        assert_eq!(handle, first);
        let sink = unsafe { &mut *handle.cast::<Sink>() };
        assert_eq!(sink.grid.runs.len(), usize::from(rows));
        let p = &mut sink.presenter;
        assert_eq!(p.profile().epoch, epoch);
        assert_eq!(p.shown_revision(), rev);
        assert!(!p.has_in_flight());
        let ack = |epoch| OutputProgress::PresentationAck {
            endpoint_id: 1,
            epoch,
            applied_revision: rev,
            presented_ns: None,
        };
        p.on_output_progress(ack(epoch - 1));
        assert_eq!(p.last_acked_revision(), (rev == 2).then_some(1));
        p.on_output_progress(ack(epoch));
        assert_eq!(p.last_acked_revision(), Some(rev));
    }
    unsafe { bm_present_drop(handle) }
}

#[test]
fn identical_cells_changing_ownership_move_between_layers() {
    let mut g = Grid::default();
    let raw = [BackmuxCell {
        ch: ' ' as u32,
        width: 1,
        ..Default::default()
    }; 4];
    let clear = [false; 4];
    g.update(&raw, None, 4, marks, &clear).unwrap();
    let clean = g.cells.clone();
    let opaque = [false, true, true, false];
    g.update(&raw, Some(&raw), 4, marks, &opaque).unwrap();
    assert_eq!(g.runs.len(), 1);
    assert_eq!((g.runs[0].col_start, g.runs[0].col_end), (1, 3));
    assert_eq!(g.cells[1], CellRecord::default());
    assert_eq!(g.chrome[1].glyph, GlyphRef::Scalar(' '));
    assert!(g.chrome[1]
        .semantic
        .contains(SemanticFlags::PROTECTED_CHROME));
    g.update(&raw, Some(&raw), 4, marks, &opaque).unwrap();
    assert!(g.runs.is_empty());
    g.update(&raw, Some(&raw), 4, marks, &clear).unwrap();
    assert_eq!(g.cells, clean);
    assert_eq!(g.chrome, [CellRecord::default(); 4]);
}

#[test]
fn failed_write_does_not_advance_display() {
    unsafe extern "C" fn reject(_: *mut c_void, _: *const c_void, _: usize) -> i32 {
        -1
    }
    unsafe extern "C" fn accept(_: *mut c_void, _: *const c_void, _: usize) -> i32 {
        0
    }
    let raw = [BackmuxCell {
        width: 1,
        ch: 'x' as u32,
        ..Default::default()
    }];
    let mut handle = std::ptr::null_mut();
    let mut modes = [0; 10];
    modes[9] = 1;
    // SAFETY: all arrays cover the stated one-cell frame. The session is unique.
    unsafe {
        assert_eq!(
            bm_present_frame(
                &mut handle,
                raw.as_ptr(),
                std::ptr::null(),
                [true].as_ptr(),
                [0].as_ptr(),
                [1, 1, 0, 0].as_ptr(),
                modes.as_ptr(),
                b"".as_ptr(),
                0,
                marks,
                reject,
                std::ptr::null_mut(),
                false,
                std::ptr::null(),
            ),
            -1
        );
        assert!(!handle.is_null());
        let sink = &*handle.cast::<Sink>();
        assert_eq!(sink.presenter.shown_revision(), 0);
        assert!(sink.presenter.has_in_flight());
        // Recover the pending write and submit the new frame in the same call.
        let next = [BackmuxCell {
            ch: 'y' as u32,
            ..raw[0]
        }];
        assert_eq!(
            bm_present_frame(
                &mut handle,
                next.as_ptr(),
                std::ptr::null(),
                [true].as_ptr(),
                [0].as_ptr(),
                [1, 1, 0, 0].as_ptr(),
                modes.as_ptr(),
                b"".as_ptr(),
                0,
                marks,
                accept,
                std::ptr::null_mut(),
                false,
                std::ptr::null(),
            ),
            0
        );
        let sink = &*handle.cast::<Sink>();
        assert_eq!(sink.presenter.profile().epoch, 1);
        assert_eq!(sink.presenter.shown_revision(), 2);
        assert!(!sink.presenter.has_in_flight());
        bm_present_drop(handle);
    }
}

#[test]
fn role_only_edits_damage_both_cursor_positions_and_retain_color_origin() {
    let mut raw = [BackmuxCell {
        ch: 65,
        width: 1,
        flags: 3,
        ..Default::default()
    }; 5];
    raw[1].flags = 12;
    raw[1].fg_idx = 42;
    raw[1].fg = [1, 2, 3];
    raw[2].flags = 0;
    raw[2].bg = [20, 30, 40];
    raw[3].attrs = crate::cell::BACKMUX_ATTR_REVERSE;
    raw[3].flags = 2;
    let chrome = [false, false, true, false, true];
    let mut g = Grid::default();
    g.update_roles(&raw, None, 5, marks, &chrome, &[], Some(0))
        .unwrap();
    assert!(g.cells[0].semantic.contains(SemanticFlags::CURSOR));
    let mut roles = [0; 5];
    roles[2] = SemanticFlags::SELECTION;
    roles[4] = SemanticFlags::DIVIDER;
    g.update_roles(&raw, Some(&raw), 5, marks, &chrome, &roles, Some(1))
        .unwrap();
    assert_eq!(g.runs.len(), 2);
    assert_eq!((g.runs[0].col_start, g.runs[0].col_end), (0, 3));
    assert_eq!(g.cells[0].semantic.0, SemanticFlags::TEXT_GLYPH);
    assert_eq!(g.cells[0].bg.provenance, ColorProvenance::Default);
    assert_eq!(g.cells[1].fg.provenance, ColorProvenance::Indexed(42));
    assert_eq!(g.cells[1].fg.rgb, [0, 215, 135]); // index 42 overrides the cached RGB
    assert_eq!(
        g.cells[1].semantic.0,
        SemanticFlags::TEXT_GLYPH | SemanticFlags::CURSOR | SemanticFlags::EXPLICIT_BLACK_BG
    );
    assert_eq!(g.chrome[2].bg, ColorSpec::truecolor(20, 30, 40));
    assert_eq!(
        g.chrome[2].semantic.0,
        SemanticFlags::TEXT_GLYPH | SemanticFlags::PROTECTED_CHROME | SemanticFlags::SELECTION
    );
    assert!(g.cells[3]
        .semantic
        .contains(SemanticFlags::EXPLICIT_BLACK_BG));
    assert_eq!(
        g.chrome[4].semantic.0,
        SemanticFlags::DIVIDER | SemanticFlags::PROTECTED_CHROME
    );
}
