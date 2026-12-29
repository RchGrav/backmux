//! Display-local FluiTTY presenter. No application or recording state is writable here.
mod cells;
#[cfg(feature = "fx")]
mod scene;
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_scroll(_: *mut c_void, _: i32, _: i32, _: i32, _: i32, _: i32) {}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_pointer(_: *mut c_void, _: u8, _: i32, _: i32, _: i64) -> bool {
    false
}

#[no_mangle]
unsafe extern "C" fn bm_scene_capture(handle: *const c_void, cells: *mut BackmuxCell, len: usize) {
    #[cfg(feature = "fx")]
    if let Some(sink) = unsafe { handle.cast::<Sink>().as_ref() } {
        // SAFETY: the caller supplies a private writable copy of the entire frame.
        scene::capture(sink, unsafe { std::slice::from_raw_parts_mut(cells, len) });
    }
    #[cfg(not(feature = "fx"))]
    let _ = (handle, cells, len);
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_due(_: *const c_void, _: i64) -> i64 {
    -1
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_prepare(
    _: *mut c_void,
    _: *const c_void,
    _: u16,
    _: u16,
    _: *const BackmuxCell,
    _: *const bool,
    _: GetMarks,
) -> bool {
    false
}
use crate::cell::BackmuxCell;
use cells::project;
use fluitty_host_adapter::HostOutputSession;
use fluitty_scene_api::*;
use std::ffi::c_void;

struct Sink {
    #[cfg(feature = "fx")]
    scene: Option<scene::Scene>,
    presenter: HostOutputSession,
    revision: u64,
    grid: Grid,
}

#[no_mangle]
unsafe extern "C" fn bm_present_drop(ptr: *mut c_void) {
    if !ptr.is_null() {
        // SAFETY: mux_present.c releases the sole handle from bm_present_frame exactly once.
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
    chrome: Vec<CellRecord>,
}

impl Grid {
    #[cfg(test)]
    fn update(
        &mut self,
        raw: &[BackmuxCell],
        previous: Option<&[BackmuxCell]>,
        cols: u16,
        marks: GetMarks,
        mask: &[bool],
    ) -> Option<()> {
        self.update_roles(raw, previous, cols, marks, mask, &[], None)
    }

    #[allow(clippy::too_many_arguments)]
    fn update_roles(
        &mut self,
        raw: &[BackmuxCell],
        previous: Option<&[BackmuxCell]>,
        cols: u16,
        marks: GetMarks,
        mask: &[bool],
        roles: &[u8],
        cursor: Option<usize>,
    ) -> Option<()> {
        self.runs.clear();
        self.runs
            .try_reserve(usize::from(cols).div_ceil(2) * (raw.len() / usize::from(cols)))
            .ok()?;
        // Limit the lifetime of interned clusters under continuous text churn.
        let rebuild =
            previous.is_none() || self.cells.len() != raw.len() || self.clusters.len() > raw.len();
        if rebuild {
            self.clusters.clear();
            self.chrome.clear();
            self.chrome.try_reserve_exact(raw.len()).ok()?;
            self.chrome.resize(raw.len(), CellRecord::default());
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
                let protected = *mask.get(index)?;
                let mut role = roles.get(index).copied().unwrap_or_default();
                if cursor == Some(index) {
                    role |= SemanticFlags::CURSOR;
                }
                if protected {
                    role |= SemanticFlags::PROTECTED_CHROME;
                }
                let prior = if protected {
                    self.chrome[index].semantic
                } else {
                    self.cells[index].semantic
                };
                if !rebuild
                    && prior.0 & !(SemanticFlags::TEXT_GLYPH | SemanticFlags::EXPLICIT_BLACK_BG)
                        == role
                    && previous?.get(index) == Some(c)
                    && protected
                        == self.chrome[index]
                            .semantic
                            .contains(SemanticFlags::PROTECTED_CHROME)
                {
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
                let mut cell = convert(c, marks, SemanticFlags(role), &mut self.clusters)?;
                if protected {
                    self.chrome[index] = cell;
                    self.cells[index] = CellRecord::default();
                } else {
                    // A literal space is free for the engine only on the source plane.
                    if cell.glyph == GlyphRef::Scalar(' ') {
                        cell.glyph = GlyphRef::Blank;
                    }
                    self.cells[index] = cell;
                    self.chrome[index] = CellRecord::default();
                }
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

fn convert(
    c: &BackmuxCell,
    marks: GetMarks,
    semantic: SemanticFlags,
    table: &mut ClusterTable,
) -> Option<CellRecord> {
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
    project(c, &buf[..n], semantic, table)
}

// Input arrays and callbacks come from mux_present.c for the duration of one synchronous call.
#[no_mangle]
unsafe extern "C" fn bm_present_frame(
    handle: *mut *mut c_void,
    raw: *const BackmuxCell,
    previous: *const BackmuxCell,
    chrome: *const bool,
    roles: *const u8,
    dims: *const u16,
    modes: *const u8,
    title: *const u8,
    title_len: usize,
    marks: GetMarks,
    write: WriteAll,
) -> i32 {
    if handle.is_null()
        || raw.is_null()
        || chrome.is_null()
        || roles.is_null()
        || dims.is_null()
        || modes.is_null()
        || title.is_null()
        || title_len > 255
    {
        return -1;
    }
    // SAFETY: mux_present.c supplies fixed-size arrays, a bounded title and exclusive handle slot.
    let [rows, cols, cursor_row, cursor_col] = unsafe { *dims.cast::<[u16; 4]>() };
    let m = unsafe { *modes.cast::<[u8; 10]>() };
    let title = unsafe { std::slice::from_raw_parts(title, title_len) };
    if rows == 0 || cols == 0 || cursor_row >= rows || cursor_col >= cols {
        return -1;
    }
    if usize::from(rows) * usize::from(cols) > (isize::MAX as usize) / size_of::<BackmuxCell>() {
        return -1;
    }
    // SAFETY: the caller borrows the complete row-major frame for this call.
    let raw = unsafe { std::slice::from_raw_parts(raw, usize::from(rows) * usize::from(cols)) };
    // SAFETY: mux_present.c supplies NULL on invalidation or resize, otherwise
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
            #[cfg(feature = "fx")]
            scene: None,
            revision: 0,
            grid: Grid::default(),
        }))
        .cast();
    }
    // SAFETY: UI thread alone owns the handle until bm_present_drop.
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
    // SAFETY: the host owns a parallel boolean plane for the entire grid.
    let mask = unsafe { std::slice::from_raw_parts(chrome, raw.len()) };
    // SAFETY: one semantic byte per host cell, borrowed until return.
    let roles = unsafe { std::slice::from_raw_parts(roles, raw.len()) };
    let cursor = (m[0] != 0)
        .then_some(usize::from(cursor_row) * usize::from(cols) + usize::from(cursor_col));
    if sink
        .grid
        .update_roles(raw, previous, cols, marks, mask, roles, cursor)
        .is_none()
    {
        return -1;
    }
    let profile = sink.presenter.profile_mut();
    let epoch = profile.epoch;
    profile.rows = rows;
    profile.cols = cols;
    profile.sync_output_2026 = m[7] != 0;
    sink.revision = sink.revision.saturating_add(1);
    let grid = &mut sink.grid;
    // Preserve Backmux's existing stacking within chrome. FluiTTY owns
    // final composition, including opaque spaces and the protected bar.
    let bar = m[9] != 0;
    let split = rows - u16::from(bar);
    let layer = |first: u16, end: u16, kind, z_order| {
        let span = usize::from(first) * usize::from(cols)..usize::from(end) * usize::from(cols);
        ProtectedLayerPayload {
            region: ProtectedRegion {
                kind,
                z_order,
                row_start: first,
                row_end: end,
                col_start: 0,
                col_end: cols,
            },
            clip: ClipTransform {
                offset_row: i32::from(first),
                clip_row_start: first,
                clip_row_end: end,
                ..ClipTransform::identity(rows, cols)
            },
            local_rows: end - first,
            local_cols: cols,
            cells: &grid.chrome[span.clone()],
            opaque_mask: &mask[span],
            clusters: &grid.clusters,
            links: &links,
        }
    };
    let layers = [
        layer(0, split, ProtectedLayerKind::CustomChrome, 0),
        layer(split, rows, ProtectedLayerKind::BottomBar, 1),
    ];
    let frame = ComposedCellFrame {
        revision: sink.revision,
        rows,
        cols,
        cells: &grid.cells,
        clusters: &grid.clusters,
        links: &links,
        row_lineage: &[],
        protected_layers: &layers[usize::from(split == 0)..1 + usize::from(bar)],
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
    // Move the same endpoint (including shown state) into the engine
    // for this submission. There is only one byte stream and one ACK owner.
    #[cfg(feature = "fx")]
    let result = if let Some(scene) = &mut sink.scene {
        std::mem::swap(scene.engine.output_mut(), &mut sink.presenter);
        let result = scene
            .engine
            .present_composed(&frame, Some(&grid.runs), &want)
            .map(|slice| send(slice.bytes, slice.batch_id, write));
        std::mem::swap(scene.engine.output_mut(), &mut sink.presenter);
        result
    } else {
        sink.presenter
            .present_clean_frame(&frame, Some(&grid.runs), &want)
            .map(|slice| send(slice.bytes, slice.batch_id, write))
    };
    #[cfg(not(feature = "fx"))]
    let result = sink
        .presenter
        .present_clean_frame(&frame, Some(&grid.runs), &want)
        .map(|slice| send(slice.bytes, slice.batch_id, write));
    let Ok(Some((batch_id, len))) = result else {
        return -1;
    };
    if len == 0 {
        return 0;
    }
    let progress = OutputProgress::WriteAccepted {
        endpoint_id: 1,
        epoch,
        batch_id,
        bytes_written: len,
        batch_complete: true,
    };
    sink.presenter.on_output_progress(progress);
    0
}

#[cfg(test)]
mod tests;

fn send(bytes: &[u8], batch: u64, write: WriteAll) -> Option<(u64, usize)> {
    // SAFETY: synchronous callback accepts the borrowed bytes before returning.
    if !bytes.is_empty() && unsafe { write(1, bytes.as_ptr().cast(), bytes.len()) } != 0 {
        return None;
    }
    Some((batch, bytes.len()))
}
