mod cells;
use cells::{cell::*, project};
use fluitty_scene_api::*;
use std::ffi::c_void;

#[test]
fn live_fields() {
    let mut t = ClusterTable::new();
    let mut c = BackmuxCell {
        ch: 97,
        width: 1,
        marks: 1,
        attrs: 255,
        flags: 0x16,
        link: 42,
        ..Default::default()
    };
    let marks = ['\u{301}'; 30];
    let r = project(&c, &marks, SemanticFlags(SemanticFlags::SELECTION), &mut t).unwrap();
    let GlyphRef::Cluster(h) = r.glyph else {
        panic!()
    };
    assert_eq!(t.get(h).unwrap().marks, marks);
    assert_eq!(r.attrs.0, 255);
    assert_eq!(r.link_id, 42);
    assert!(r.flags.is_wrapped());
    assert!(r.semantic.contains(SemanticFlags::SELECTION));
    assert_eq!(r.fg.provenance, ColorProvenance::Indexed(0));
    assert_eq!(r.bg.provenance, ColorProvenance::Default);
    assert!(project(&c, &['x'; 31], SemanticFlags::NONE, &mut t).is_none());
    c.flags = 0;
    c.marks = 0;
    assert_eq!(
        project(&c, &[], SemanticFlags::NONE, &mut t)
            .unwrap()
            .bg
            .provenance,
        ColorProvenance::TrueColor
    );
    c.ch = 0xd800;
    assert!(project(&c, &[], SemanticFlags::NONE, &mut t).is_none());
    assert!(DamageRun::new(0, 1, 2, 1, 2).is_some());
    assert!(DamageRun::new(0, 1, 3, 1, 2).is_none());
}

extern "C" {
    fn fixture_compare(reference: *const c_void, data: *const u8, n: usize) -> i32;
    fn fixture_open(
        data: *const u8,
        n: usize,
        cells: *mut *const BackmuxCell,
        dims: *mut u16,
        seq: *mut u64,
        modes: *mut u8,
    ) -> *mut c_void;
    fn fixture_close(s: *mut c_void);
    fn backmux_marks(id: u32) -> *const u32;
}
struct Fixture(*mut c_void);
impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: sole owner of a successful fixture_open.
        unsafe { fixture_close(self.0) }
    }
}

#[test]
fn cold_grid() {
    let data = std::fs::read(
        std::env::var_os("BM_SNAPSHOT")
            .expect("set BM_SNAPSHOT to an isolated Window Panel .altscreen"),
    )
    .unwrap();
    let mut ptr = std::ptr::null();
    let mut dims = [0; 4];
    let mut modes = [0; 8];
    let mut output_seq = 0;
    // SAFETY: fixture.c initializes these outputs on success. Only this test uses C.
    let owner = Fixture(unsafe {
        fixture_open(
            data.as_ptr(),
            data.len(),
            &mut ptr,
            dims.as_mut_ptr(),
            &mut output_seq,
            modes.as_mut_ptr(),
        )
    });
    assert!(!owner.0.is_null());
    let [rows, cols, cursor_row, cursor_col] = dims;
    // SAFETY: parsed rows * cols remain allocated until owner drops.
    let raw = unsafe { std::slice::from_raw_parts(ptr, usize::from(rows) * usize::from(cols)) };
    let mut clusters = ClusterTable::new();
    let mut cells = Vec::with_capacity(raw.len());
    for c in raw {
        let mut marks = vec![];
        if c.marks != 0 {
            // SAFETY: parser interned the terminated sequence in this process.
            let p = unsafe { backmux_marks(c.marks) };
            assert!(!p.is_null());
            for i in 0..=MAX_COMBINING_MARKS {
                let v = unsafe { *p.add(i) };
                if v == 0 {
                    break;
                }
                marks.push(char::from_u32(v).unwrap());
            }
        }
        cells.push(project(c, &marks, SemanticFlags::NONE, &mut clusters).unwrap());
    }
    // One synthetic source represents the outer terminal, with no inferred UI regions.
    let layout = LayoutRevision {
        layout_seq: 1,
        rows,
        cols,
        panes: vec![],
        protected_layers: vec![],
    };
    let view = TerminalSnapshotView {
        source: SourceRevision {
            pane_id: 1,
            buffer_epoch: 1,
            alt_screen: modes[0] != 0,
            commit_seq: 1,
            output_seq,
        },
        scroll: ScrollLineage {
            scroll_epoch: 1,
            logical_top_line: 0,
            last_move: None,
        },
        rows,
        cols,
        cursor_row,
        cursor_col,
        cursor_visible: modes[1] != 0,
        cells: &cells,
        clusters: &clusters,
        layout: &layout,
    };
    let links = Osc8LinkTable::new();
    let frame = ComposedCellFrame {
        revision: view.source.commit_seq,
        rows,
        cols,
        cells: view.cells,
        clusters: view.clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &[],
    };
    frame.validate().unwrap();
    present(&owner, &frame, &view, modes);
    let mut text = String::new();
    for y in 0..rows {
        let mut trail = false;
        for x in 0..cols {
            let r = view.cell(y, x).unwrap();
            assert_eq!(frame.cell(y, x), Some(r));
            let c = raw[usize::from(y) * usize::from(cols) + usize::from(x)];
            assert_eq!(
                (r.width, r.attrs.0, r.fg.rgb, r.bg.rgb),
                (c.width, c.attrs, c.fg, c.bg)
            );
            assert_eq!(r.width == 0, trail);
            trail = r.width == 2;
            match r.glyph {
                GlyphRef::Blank => {
                    assert_eq!(c.ch, 0);
                    if r.width != 0 {
                        text.push(' ')
                    }
                }
                GlyphRef::Scalar(ch) => {
                    assert_eq!(ch as u32, c.ch);
                    text.push(ch)
                }
                GlyphRef::Cluster(h) => {
                    let g = view.clusters.get(h).unwrap();
                    assert_eq!(g.base as u32, c.ch);
                    text.push(g.base);
                    text.extend(&g.marks)
                }
            }
        }
        assert!(!trail);
        text.push('\n');
    }
    assert!(text.contains("Window Panel"));
    assert!(view.cell(rows, 0).is_none());
    eprintln!("{cols}x{rows} checked {} cells", raw.len());
}

#[test]
fn scroll_across_mask_boundary() {
    // A 65-row displacement in a 70-row terminal. Mirror the borrowed
    // more_wraps word before returning from the movement callback.
    let mut extra = [1];
    let m =
        ScrollMoveRect::from_inclusive_bounds(70, 252, false, 0, 251, 65, 0, 5, 1 << 63, &extra)
            .unwrap();
    extra[0] = 0;
    assert_eq!(extra[0], 0);
    assert_eq!(m.right_excl, 252);
    assert!(m.displaced_row_wraps(63));
    assert!(m.displaced_row_wraps(64));
    assert!(!m.displaced_row_wraps(65));
    assert!(
        ScrollMoveRect::from_inclusive_bounds(70, 252, false, 0, 252, 65, 0, 5, 0, &[]).is_none()
    );
}

fn present(
    owner: &Fixture,
    frame: &ComposedCellFrame,
    view: &TerminalSnapshotView,
    modes: [u8; 8],
) {
    use fluitty_present::CleanFramePresenter;
    use fluitty_render::DamageSet;
    let want = TerminalModeWant {
        cursor_row: view.cursor_row,
        cursor_col: view.cursor_col,
        cursor_visible: view.cursor_visible,
        app_cursor_keys: modes[2] != 0,
        app_keypad: modes[3] != 0,
        bracketed_paste: modes[4] != 0,
        focus_report: modes[5] != 0,
        mouse_mode: MouseReportMode::from_u8(modes[6]),
        mouse_sgr: modes[7] != 0,
        ..Default::default()
    };
    let mut p = CleanFramePresenter::new(1, 1);
    let mut damage = DamageSet::new(frame.rows, frame.cols);
    damage.add_rect(0, frame.rows, 0, frame.cols);
    let first = p
        .present_clean_frame(frame, Some(&damage.runs()), &want)
        .unwrap();
    let batch_id = first.batch_id;
    let mut output = first.bytes.to_vec();
    let accepted = |batch_id, bytes_written, batch_complete| OutputProgress::WriteAccepted {
        endpoint_id: 1,
        epoch: 1,
        batch_id,
        bytes_written,
        batch_complete,
    };
    p.on_progress(accepted(batch_id, 1, false));
    assert_eq!(p.shown_revision(), 0);
    assert_eq!(p.pending_bytes(), &output[1..]);
    p.on_progress(accepted(batch_id, output.len() - 1, true));
    assert_eq!(p.shown_revision(), 1);
    assert_eq!(p.last_acked_revision(), None);
    let check = |bytes: &[u8]| {
        // SAFETY: both pointers are live through the synchronous decode.
        assert_eq!(
            unsafe { fixture_compare(owner.0, bytes.as_ptr(), bytes.len()) },
            0
        );
    };
    check(&output);
    damage.clear();
    assert!(p
        .present_clean_frame(frame, Some(&damage.runs()), &want)
        .unwrap()
        .bytes
        .is_empty());
    // Exercise a one-cell edit and restoration against the captured screen.
    let mut edited = frame.cells.to_vec();
    let i = edited
        .iter()
        .position(|c| c.width == 1 && c.glyph != GlyphRef::Scalar('!'))
        .unwrap();
    edited[i].glyph = GlyphRef::Scalar('!');
    damage.add_cell(
        (i / usize::from(frame.cols)) as u16,
        (i % usize::from(frame.cols)) as u16,
    );
    for (revision, cells) in [(2, edited.as_slice()), (3, frame.cells)] {
        let target = ComposedCellFrame {
            revision,
            cells,
            ..frame.clone()
        };
        let patch = p
            .present_clean_frame(&target, Some(&damage.runs()), &want)
            .unwrap();
        let (id, n) = (patch.batch_id, patch.bytes.len());
        assert!(n > 0);
        output.extend_from_slice(patch.bytes);
        p.on_progress(accepted(id, n, true));
        assert_eq!(p.shown_revision(), revision);
    }
    check(&output);
    eprintln!("FluiTTY cold + edit + restore {} bytes", output.len());
}
