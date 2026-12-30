//! Display-local FluiTTY presenter. No application or recording state is writable here.
mod cells;
mod retained;
pub(crate) use retained::Paint;
#[cfg(feature = "fx")]
mod behavior_checkpoint;
#[cfg(feature = "fx")]
pub mod behavior_sidecar;
#[cfg(all(test, feature = "web", feature = "fx"))]
pub(crate) use scene::behavior_frame;
#[cfg(all(feature = "web", feature = "fx"))]
pub(crate) use scene::render_archive;
#[cfg(feature = "fx")]
pub mod behavior_sync;
#[cfg(feature = "fx")]
mod scene;
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_copy_stats(_: *const c_void, _: *mut c_void) -> bool {
    false
}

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
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_attach(
    _: *mut c_void,
    _: *const std::os::raw::c_char,
    _: u64,
    _: u64,
    _: u16,
) -> bool {
    false
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_detach(_: *mut c_void) {}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_drain_packet(_: *mut c_void, _: *mut u8, _: usize) -> usize {
    0
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_ingest_live(
    _: *mut c_void,
    _: *const u8,
    _: usize,
    _: u64,
) -> bool {
    false
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_checkpoint(_: *mut c_void, _: bool) -> bool {
    false
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_seek(_: *mut c_void, _: u64, _: *mut u64, _: *mut usize) -> bool {
    false
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_status(
    _: *const c_void,
    _: *mut u64,
    _: *mut u64,
    _: *mut u64,
) -> i32 {
    -1
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_behavior_player_open(_: *const std::os::raw::c_char, _: bool) -> *mut c_void {
    std::ptr::null_mut()
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_behavior_player_seek(_: *mut c_void, _: u64, _: *mut u64, _: *mut usize) -> bool {
    false
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_behavior_player_drop(_: *mut c_void) {}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_behavior_player_origin_ns(_: *const c_void) -> u64 {
    0
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_behavior_player_render(
    _: *mut c_void,
    _: *mut BackmuxCell,
    _: u16,
    _: u16,
    _: *mut u8,
    _: GetMarks,
) -> bool {
    false
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_follower(_: *mut c_void) -> *mut c_void {
    std::ptr::null_mut()
}
#[cfg(not(feature = "fx"))]
#[no_mangle]
extern "C" fn bm_scene_behavior_matches(_: *mut c_void, _: *const c_void) -> bool {
    false
}
use crate::cell::BackmuxCell;
use cells::project;
use fluitty_host_adapter::{FluittyScheduler, HostOutputSession};
use fluitty_scene_api::*;
use std::ffi::c_void;
use std::sync::Arc;

fn scheduler_options(
    hardware: usize,
    workers: Option<&str>,
    uncapped: bool,
) -> (u16, PerformancePolicy) {
    let width = workers
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|n| (1..=32).contains(n))
        .unwrap_or_else(|| hardware.clamp(2, 32) as u16);
    // A width override alone must not select the uncapped hot-spin policy.
    let policy = if uncapped {
        PerformancePolicy::Uncapped
    } else {
        PerformancePolicy::Auto
    };
    (width, policy)
}

pub(super) fn shared_host_scheduler() -> Arc<FluittyScheduler> {
    let (width, policy) = scheduler_options(
        std::thread::available_parallelism().map_or(2, usize::from),
        std::env::var("BACKMUX_FLUITTY_WORKERS").ok().as_deref(),
        std::env::var_os("BACKMUX_UNCAPPED").is_some_and(|v| v == "1"),
    );
    Arc::new(FluittyScheduler::from_policy(width, policy))
}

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
type WriteAll = unsafe extern "C" fn(*mut c_void, *const c_void, usize) -> i32;

// Presentation planes are updated only for committed graph damage.
#[derive(Default)]
struct Grid {
    scheduler: Option<Arc<FluittyScheduler>>,
    desktop: Option<retained::Desktop>,
    cells: Vec<CellRecord>,
    clusters: ClusterTable,
    runs: Vec<DamageRun>,
    chrome: Vec<CellRecord>,
}

#[cfg(test)]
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
        self.project_display(
            retained::Frame {
                raw,
                mask,
                roles,
                cols,
                rows: (raw.len() / usize::from(cols)) as u16,
                marks,
                display: None,
            },
            previous.is_none(),
            cursor,
        )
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
    context: *mut c_void,
    assume: bool,
    display: *const retained::Display,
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
    if rows == 0 || cols == 0 || rows > 1000 || cols > 1000 {
        return -1;
    }
    let cursor_row = cursor_row.min(rows - 1);
    let cursor_col = cursor_col.min(cols - 1);
    if usize::from(rows) * usize::from(cols) > (isize::MAX as usize) / size_of::<BackmuxCell>() {
        return -1;
    }
    // SAFETY: the caller borrows the complete row-major frame for this call.
    let raw = unsafe { std::slice::from_raw_parts(raw, usize::from(rows) * usize::from(cols)) };
    let links = Osc8LinkTable::new();
    let slot = unsafe { &mut *handle };
    if slot.is_null() {
        let scheduler = shared_host_scheduler();
        *slot = Box::into_raw(Box::new(Sink {
            presenter: HostOutputSession::with_scheduler(
                ViewProfile {
                    endpoint_id: 1,
                    epoch: 1,
                    preferred_protocol: ProtocolKind::AnsiCell,
                    supported_protocols: vec![ProtocolKind::AnsiCell],
                    ..Default::default()
                },
                PerformancePolicy::Uncapped,
                Arc::clone(&scheduler),
            ),
            #[cfg(feature = "fx")]
            scene: None,
            grid: Grid {
                scheduler: Some(scheduler),
                ..Grid::default()
            },
            revision: 0,
        }))
        .cast();
    }
    // SAFETY: UI thread alone owns the handle until bm_present_drop.
    let sink = unsafe { &mut *(*slot).cast::<Sink>() };
    // A cold host shadow requires full damage. Only a new geometry resets
    // the terminal endpoint, which would otherwise emit ED2 on every reset.
    let profile = sink.presenter.profile();
    let resized = (rows, cols) != (profile.rows, profile.cols);
    if resized && sink.revision != 0 {
        let Some(next) = profile.epoch.checked_add(1) else {
            return -1;
        };
        sink.presenter.invalidate_endpoint(next);
        sink.revision = 0;
    } else if let Some(batch) = sink.presenter.pending_batch_id() {
        // A rejected write remains in flight. Acknowledge its retry before
        // submitting new cells, or the presenter would return only that retry.
        let Some((_, len)) = send(sink.presenter.pending_bytes(), batch, write, context) else {
            return -1;
        };
        accepted(&mut sink.presenter, batch, len);
    }

    if assume {
        if previous.is_null() {
            return -1;
        }
        // SAFETY: comp_assume copied this exact geometry. Consume the
        // external baseline before writing any inspection shadow cells.
        let before = unsafe { std::slice::from_raw_parts(previous, raw.len()) };
        let mut clusters = ClusterTable::new();
        let Some(cells) = before
            .iter()
            .map(|c| retained::source_cell(c, marks, 0, &mut clusters))
            .collect::<Option<Vec<_>>>()
        else {
            return -1;
        };
        let frame = ComposedCellFrame {
            revision: 0,
            rows,
            cols,
            cells: &cells,
            clusters: &clusters,
            links: &links,
            row_lineage: &[],
            protected_layers: &[],
        };
        if !matches!(sink.presenter.assume_display(&frame), Ok(true)) {
            return -1;
        }
    }

    // SAFETY: the host owns a parallel boolean plane for the entire grid.
    let mask = unsafe { std::slice::from_raw_parts(chrome, raw.len()) };
    // SAFETY: one semantic byte per host cell, borrowed until return.
    let roles = unsafe { std::slice::from_raw_parts(roles, raw.len()) };
    let cursor = (m[0] != 0)
        .then_some(usize::from(cursor_row) * usize::from(cols) + usize::from(cursor_col));
    let input = retained::Frame {
        raw,
        mask,
        roles,
        cols,
        rows,
        marks,
        // SAFETY: optional display and all nested data are borrowed for this call.
        display: unsafe { display.as_ref() },
    };
    if sink
        .grid
        .project_display(input, resized || previous.is_null(), cursor)
        .is_none()
    {
        // Retained metadata can lag a split or drag. Discard any partially
        // staged graph and publish the host's complete image in this call.
        if input.display.is_none()
            || sink
                .grid
                .project_display(
                    retained::Frame {
                        display: None,
                        ..input
                    },
                    true,
                    cursor,
                )
                .is_none()
        {
            return -1;
        }
    }
    #[cfg(feature = "fx")]
    if let Some(scene) = &mut sink.scene {
        if scene
            .sync_committed(&sink.grid, rows, cols, raw, marks)
            .is_none()
        {
            return -1;
        }
    }
    let profile = sink.presenter.profile_mut();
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
        let runs = (!scene.visibility_changed).then_some(grid.runs.as_slice());
        scene.visibility_changed = false;
        if scene.hidden {
            sink.presenter
                .present_clean_frame(&frame, runs, &want)
                .map(|slice| send(slice.bytes, slice.batch_id, write, context))
        } else {
            std::mem::swap(scene.engine.output_mut(), &mut sink.presenter);
            let result = scene
                .engine
                .present_composed(&frame, runs, &want)
                .map(|slice| send(slice.bytes, slice.batch_id, write, context));
            std::mem::swap(scene.engine.output_mut(), &mut sink.presenter);
            result
        }
    } else {
        sink.presenter
            .present_clean_frame(&frame, Some(&grid.runs), &want)
            .map(|slice| send(slice.bytes, slice.batch_id, write, context))
    };
    #[cfg(not(feature = "fx"))]
    let result = sink
        .presenter
        .present_clean_frame(&frame, Some(&grid.runs), &want)
        .map(|slice| send(slice.bytes, slice.batch_id, write, context));
    let Ok(Some((batch_id, len))) = result else {
        return -1;
    };
    // Publish the inspection shadow only after accepting the entire byte sequence.
    if let Some(display) = unsafe { display.as_ref() } {
        if !display.shown.is_null() {
            let shown = unsafe { std::slice::from_raw_parts_mut(display.shown, raw.len()) };
            for r in &grid.runs {
                let i = usize::from(r.row) * usize::from(cols);
                let span = i + usize::from(r.col_start)..i + usize::from(r.col_end);
                shown[span.clone()].copy_from_slice(&raw[span]);
            }
        }
    }
    if len != 0 {
        accepted(&mut sink.presenter, batch_id, len);
    }
    0
}

fn accepted(presenter: &mut HostOutputSession, batch_id: u64, len: usize) {
    presenter.on_output_progress(OutputProgress::WriteAccepted {
        endpoint_id: 1,
        epoch: presenter.profile().epoch,
        batch_id,
        bytes_written: len,
        batch_complete: true,
    });
}

#[cfg(test)]
mod tests;

fn send(bytes: &[u8], batch: u64, write: WriteAll, context: *mut c_void) -> Option<(u64, usize)> {
    // SAFETY: synchronous callback accepts the borrowed bytes before returning.
    if !bytes.is_empty() && unsafe { write(context, bytes.as_ptr().cast(), bytes.len()) } != 0 {
        return None;
    }
    Some((batch, bytes.len()))
}
