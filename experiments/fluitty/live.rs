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

fn convert(
    raw: &[BackmuxCell],
    marks: GetMarks,
    table: &mut ClusterTable,
) -> Option<Vec<CellRecord>> {
    let mut out = Vec::new();
    out.try_reserve_exact(raw.len()).ok()?;
    for c in raw {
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
        out.push(project(c, &buf[..n], SemanticFlags::NONE, table)?);
    }
    Some(out)
}

// Input arrays and callbacks come from live.c in this test binary only.
#[no_mangle]
unsafe extern "C" fn demo_frame(
    handle: *mut *mut c_void,
    raw: *const BackmuxCell,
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
    let mut clusters = ClusterTable::new();
    let Some(cells) = convert(raw, marks, &mut clusters) else {
        return -1;
    };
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
        }))
        .cast();
    }
    // SAFETY: UI thread alone owns the handle until demo_drop.
    let sink = unsafe { &mut *(*slot).cast::<Sink>() };
    let profile = sink.presenter.profile_mut();
    profile.rows = rows;
    profile.cols = cols;
    profile.sync_output_2026 = m[7] != 0;
    sink.revision = sink.revision.saturating_add(1);
    let frame = ComposedCellFrame {
        revision: sink.revision,
        rows,
        cols,
        cells: &cells,
        clusters: &clusters,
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
    let Ok(slice) = sink.presenter.present_clean_frame(&frame, None, &want) else {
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
        epoch: 1,
        batch_id: slice.batch_id,
        bytes_written: slice.bytes.len(),
        batch_complete: true,
    };
    sink.presenter.on_output_progress(progress);
    0
}
