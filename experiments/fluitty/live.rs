// Test executable only. One presenter per full-screen mux client.
// Drop all C borrows before returning. Never touch the user's installed mux.
mod cells;
use cells::{cell::BackmuxCell, project};
use fluitty_host_adapter::HostOutputSession;
use fluitty_scene_api::*;
use std::ffi::c_void;

struct Sink {
    presenter: HostOutputSession,
    revision: u64,
    grid: Grid,
}

#[no_mangle]
unsafe extern "C" fn demo_drop(ptr: *mut c_void) {
    if !ptr.is_null() {
        // SAFETY: live.c releases the sole handle from demo_frame exactly once.
        drop(unsafe { Box::from_raw(ptr.cast::<Sink>()) });
    }
}

type GetMarks = unsafe extern "C" fn(u32) -> *const u32;
type WriteAll = unsafe extern "C" fn(i32, *const c_void, usize) -> i32;

// The C shadow is valid only after successful output. Scan it once until
// the host publishes damage. No C references survive this call.
#[derive(Default)]
struct Grid {
    cells: Vec<CellRecord>,
    clusters: ClusterTable,
    runs: Vec<DamageRun>,
}

impl Grid {
    fn update(
        &mut self,
        raw: &[BackmuxCell],
        previous: Option<&[BackmuxCell]>,
        cols: u16,
        marks: GetMarks,
    ) -> Option<()> {
        self.runs.clear();
        // Limit the lifetime of interned clusters under continuous text churn.
        let rebuild =
            previous.is_none() || self.cells.len() != raw.len() || self.clusters.len() > raw.len();
        if rebuild {
            self.clusters.clear();
            self.cells.clear();
            self.cells.try_reserve_exact(raw.len()).ok()?;
            self.cells.resize(raw.len(), CellRecord::default());
        }
        let stride = usize::from(cols);
        for (y, row) in raw.chunks_exact(stride).enumerate() {
            let start = y * stride;
            let mut span = None;
            for (x, c) in row.iter().enumerate() {
                let index = start + x;
                if !rebuild && previous?.get(index) == Some(c) {
                    if let Some(left) = span.take() {
                        self.runs.push(DamageRun {
                            row: y as u16,
                            col_start: left,
                            col_end: x as u16,
                        });
                    }
                    continue;
                }
                span.get_or_insert(x as u16);
                self.cells[index] = convert(c, marks, &mut self.clusters)?;
            }
            if let Some(left) = span {
                self.runs.push(DamageRun {
                    row: y as u16,
                    col_start: left,
                    col_end: cols,
                });
            }
        }
        Some(())
    }
}

fn convert(c: &BackmuxCell, marks: GetMarks, table: &mut ClusterTable) -> Option<CellRecord> {
    let mut buf = ['\0'; MAX_COMBINING_MARKS];
    let mut n = 0;
    if c.marks != 0 {
        // SAFETY: process-interned sequence, terminated by zero.
        let p = unsafe { marks(c.marks) };
        if p.is_null() {
            return None;
        }
        for ch in &mut buf {
            let v = unsafe { *p.add(n) };
            if v == 0 {
                break;
            }
            *ch = char::from_u32(v)?;
            n += 1;
        }
    }
    project(c, &buf[..n], SemanticFlags::NONE, table)
}

// Input arrays and callbacks come from live.c in this test binary only.
#[no_mangle]
unsafe extern "C" fn demo_frame(
    handle: *mut *mut c_void,
    raw: *const BackmuxCell,
    previous: *const BackmuxCell,
    dims: *const u16,
    modes: *const u8,
    title: *const u8,
    title_len: usize,
    marks: GetMarks,
    write: WriteAll,
) -> i32 {
    if handle.is_null()
        || raw.is_null()
        || dims.is_null()
        || modes.is_null()
        || title.is_null()
        || title_len > 255
    {
        return -1;
    }
    // SAFETY: live.c supplies fixed-size arrays, a bounded title and exclusive handle slot.
    let [rows, cols, cursor_row, cursor_col] = unsafe { *dims.cast::<[u16; 4]>() };
    let m = unsafe { *modes.cast::<[u8; 9]>() };
    let title = unsafe { std::slice::from_raw_parts(title, title_len) };
    if rows == 0 || cols == 0 || cursor_row >= rows || cursor_col >= cols {
        return -1;
    }
    // SAFETY: the caller borrows the complete row-major frame for this call.
    let raw = unsafe { std::slice::from_raw_parts(raw, usize::from(rows) * usize::from(cols)) };
    // SAFETY: live.c supplies NULL on invalidation or resize, otherwise
    // the same-sized immutable comp_shown shadow.
    let previous =
        (!previous.is_null()).then(|| unsafe { std::slice::from_raw_parts(previous, raw.len()) });
    let links = Osc8LinkTable::new();
    let slot = unsafe { &mut *handle };
    if slot.is_null() {
        *slot = Box::into_raw(Box::new(Sink {
            presenter: HostOutputSession::new(
                ViewProfile {
                    endpoint_id: 1,
                    epoch: 1,
                    preferred_protocol: ProtocolKind::AnsiCell,
                    supported_protocols: vec![ProtocolKind::AnsiCell],
                    ..Default::default()
                },
                PerformancePolicy::Uncapped,
            ),
            revision: 0,
            grid: Grid::default(),
        }))
        .cast();
    }
    // SAFETY: UI thread alone owns the handle until demo_drop.
    let sink = unsafe { &mut *(*slot).cast::<Sink>() };
    // An invalid host shadow requires a fresh baseline even at the same size.
    // A changed shape can also have the same number of cells as the old one.
    let profile = sink.presenter.profile();
    let reset = previous.is_none() || (rows, cols) != (profile.rows, profile.cols);
    if reset && sink.revision != 0 {
        let Some(next) = profile.epoch.checked_add(1) else {
            return -1;
        };
        sink.presenter.invalidate_endpoint(next);
        sink.revision = 0;
    }
    let previous = if reset { None } else { previous };
    if sink.grid.update(raw, previous, cols, marks).is_none() {
        return -1;
    }
    let profile = sink.presenter.profile_mut();
    let epoch = profile.epoch;
    profile.rows = rows;
    profile.cols = cols;
    profile.sync_output_2026 = m[7] != 0;
    sink.revision = sink.revision.saturating_add(1);
    let frame = ComposedCellFrame {
        revision: sink.revision,
        rows,
        cols,
        cells: &sink.grid.cells,
        clusters: &sink.grid.clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &[],
    };
    let want = TerminalModeWant {
        cursor_row,
        cursor_col,
        cursor_visible: m[0] != 0,
        cursor_shape: CursorShape::from_decscusr(m[1]),
        app_cursor_keys: m[2] != 0,
        app_keypad: m[3] != 0,
        bracketed_paste: m[4] != 0,
        focus_report: m[5] != 0,
        mouse_mode: MouseReportMode::from_u8(m[6]),
        mouse_sgr: true,
        sync_output_2026: m[7] != 0,
        bell_count: u32::from(m[8]),
        title: String::from_utf8_lossy(title).into_owned(),
    };
    let Ok(slice) = sink
        .presenter
        .present_clean_frame(&frame, Some(&sink.grid.runs), &want)
    else {
        return -1;
    };
    if slice.bytes.is_empty() {
        return 0;
    }
    // SAFETY: the existing synchronous host writer consumes the borrowed slice here.
    if unsafe { write(1, slice.bytes.as_ptr().cast(), slice.bytes.len()) } != 0 {
        return -1;
    }
    let progress = OutputProgress::WriteAccepted {
        endpoint_id: 1,
        epoch,
        batch_id: slice.batch_id,
        bytes_written: slice.bytes.len(),
        batch_complete: true,
    };
    sink.presenter.on_output_progress(progress);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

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
        g.update(&a, None, 6, marks).unwrap();
        assert_eq!(g.runs.len(), 2);
        g.update(&a, Some(&a), 6, marks).unwrap();
        assert!(g.runs.is_empty());
        let mut b = a;
        b[0].attrs = 0x80;
        b[4].ch = '界' as u32;
        b[4].width = 2;
        b[5].width = 0;
        b[6].ch = 'e' as u32;
        b[6].marks = 1;
        b[11].bg = [1, 2, 3];
        g.update(&b, Some(&a), 6, marks).unwrap();
        let bounds: Vec<_> = g
            .runs
            .iter()
            .map(|r| (r.row, r.col_start, r.col_end))
            .collect();
        assert_eq!(bounds, [(0, 0, 1), (0, 4, 6), (1, 0, 1), (1, 5, 6)]);
        let mut cold = Grid::default();
        cold.update(&b, None, 6, marks).unwrap();
        assert_eq!(g.cells, cold.cells);
        assert_eq!(g.clusters, cold.clusters);
        g.update(&a, Some(&b), 6, marks).unwrap();
        cold.update(&a, None, 6, marks).unwrap();
        assert_eq!(g.cells, cold.cells);
        g.update(&a, None, 4, marks).unwrap();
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
    fn reconnect_reuses_session_without_stale_receipts() {
        unsafe extern "C" fn accept(_: i32, _: *const c_void, _: usize) -> i32 {
            0
        }
        let raw = [BackmuxCell {
            width: 1,
            ..Default::default()
        }; 12];
        let mut handle = std::ptr::null_mut();
        let mut first = std::ptr::null_mut();
        for (epoch, rows, cols, valid) in [(1, 2, 6, false), (2, 2, 6, false), (3, 3, 4, true)] {
            let previous = if valid {
                raw.as_ptr()
            } else {
                std::ptr::null()
            };
            // SAFETY: each input spans the whole synchronous call. The
            // exclusively held handle is released after the final frame.
            let status = unsafe {
                demo_frame(
                    &mut handle,
                    raw.as_ptr(),
                    previous,
                    [rows, cols, 0, 0].as_ptr(),
                    [0; 9].as_ptr(),
                    b"".as_ptr(),
                    0,
                    marks,
                    accept,
                )
            };
            assert_eq!(status, 0);
            if epoch == 1 {
                first = handle;
            }
            assert_eq!(handle, first);
            let sink = unsafe { &mut *handle.cast::<Sink>() };
            assert_eq!(sink.grid.runs.len(), usize::from(rows));
            let p = &mut sink.presenter;
            assert_eq!(p.profile().epoch, epoch);
            assert_eq!(p.shown_revision(), 1);
            assert!(!p.has_in_flight());
            let ack = |epoch| OutputProgress::PresentationAck {
                endpoint_id: 1,
                epoch,
                applied_revision: 1,
                presented_ns: None,
            };
            p.on_output_progress(ack(epoch - 1));
            assert_eq!(p.last_acked_revision(), None);
            p.on_output_progress(ack(epoch));
            assert_eq!(p.last_acked_revision(), Some(1));
        }
        unsafe { demo_drop(handle) }
    }
}
