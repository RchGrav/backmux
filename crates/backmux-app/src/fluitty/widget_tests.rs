use super::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

const ROWS: usize = 60;
const COLS: usize = 200;
const AREA: usize = ROWS * COLS;

#[derive(Clone, Copy, Default)]
struct Counts {
    calls: usize,
    bytes: usize,
    large: usize,
}

thread_local! {
    static COUNTS: Cell<Option<Counts>> = const { Cell::new(None) };
}

fn count(size: usize) {
    COUNTS.with(|counter| {
        if let Some(mut c) = counter.get() {
            c.calls += 1;
            c.bytes += size;
            c.large += usize::from(size >= AREA * size_of::<BackmuxCell>());
            counter.set(Some(c));
        }
    });
}

#[global_allocator]
static ALLOC: Meter = Meter;

struct Meter;

// SAFETY: all operations delegate unchanged to System. The counter has
// constant initialization and no heap allocations or thread-local destructor.
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size);
        unsafe { System.realloc(p, layout, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

unsafe extern "C" fn marks(_: u32) -> *const u32 {
    std::ptr::null()
}

unsafe extern "C" fn accept(_: *mut c_void, _: *const c_void, _: usize) -> i32 {
    0
}

#[derive(Clone, Copy, Debug)]
enum Motion {
    Slide,
    Float,
    Playback,
}

// Measure the compositor thread from prepared C grids through ANSI output and
// acknowledgement. Excludes terminal I/O, decoding, and worker allocations.
#[test]
#[ignore = "run in dev-fast with --ignored --nocapture --test-threads=1"]
fn measure_widget_frames() {
    for motion in [Motion::Slide, Motion::Float, Motion::Playback] {
        measure(motion);
    }
}

fn measure(motion: Motion) {
    let blank = BackmuxCell {
        width: 1,
        flags: 3,
        ..Default::default()
    };
    let mut raw = vec![blank; AREA];
    let mut shown = raw.clone();
    let mut mask = vec![false; AREA];
    let roles = vec![0; AREA];
    let mut tags = vec![0; AREA];
    let mut indices = vec![0; AREA];
    let mut values = raw.clone();
    let mut paint = Paint {
        indices: indices.as_mut_ptr(),
        tags: tags.as_mut_ptr(),
        values: values.as_mut_ptr(),
        count: 0,
        capacity: AREA,
    };
    let mut handle = std::ptr::null_mut();
    let tty = raw.clone();
    let source = Source {
        id: 7,
        generation: 1,
        base: 0,
        row: 0,
        col: 0,
        rows: ROWS as i32,
        cols: COLS as i32,
        height: ROWS as u16,
        width: COLS as u16,
        pan_up: 0,
        pan_right: 0,
        alternate: false,
        damage: std::ptr::null(),
        cells: if matches!(motion, Motion::Float) {
            tty.as_ptr()
        } else {
            std::ptr::null()
        },
    };
    const WARM: usize = 16;
    const N: usize = 128;
    let mut times = [0; N];
    let mut totals = Counts::default();
    for i in 0..(WARM + N) {
        match motion {
            Motion::Slide => {
                for (j, cell) in raw.iter_mut().enumerate() {
                    cell.ch = b'A' as u32 + ((j + i) % 26) as u32;
                }
            }
            Motion::Float => {
                paint.count = 0;
                tags.fill(0);
                mask.fill(false);
                raw.fill(blank);
                for row in 10..22 {
                    for col in (i % 128)..(i % 128 + 40) {
                        let j = row * COLS + col;
                        raw[j].ch = b'*' as u32;
                        mask[j] = true;
                        paint.mark(j, 101, raw[j]);
                    }
                }
            }
            Motion::Playback => {
                let j = (i % ROWS) * COLS;
                for cell in &mut raw[j..j + 80] {
                    cell.ch = b'A' as u32 + (i % 26) as u32;
                }
            }
        }
        let display = Display {
            sources: &source,
            count: 1,
            edges: [].as_ptr(),
            edge_count: 0,
            paint: &paint,
            snapshot: matches!(motion, Motion::Slide),
            shown: shown.as_mut_ptr(),
        };
        let previous = if i == 0 {
            std::ptr::null()
        } else {
            shown.as_ptr()
        };
        COUNTS.set(Some(totals));
        let start = Instant::now();
        // SAFETY: all planes are AREA cells, owned here throughout submission.
        let rc = unsafe {
            bm_present_frame(
                &mut handle,
                raw.as_ptr(),
                previous,
                mask.as_ptr(),
                roles.as_ptr(),
                [ROWS as u16, COLS as u16, 0, 0].as_ptr(),
                [0, 0, 0, 0, 0, 0, 0, 1, 0, 0].as_ptr(),
                b"".as_ptr(),
                0,
                marks,
                accept,
                std::ptr::null_mut(),
                false,
                &display,
            )
        };
        let elapsed = start.elapsed().as_nanos();
        let measured = COUNTS.take().unwrap();
        assert_eq!(rc, 0);
        assert_eq!(shown, raw);
        if i >= WARM {
            totals = measured;
            times[i - WARM] = elapsed;
        }
    }
    unsafe { bm_present_drop(handle) }
    times.sort_unstable();
    println!(
        "{motion:?} p50 {:.1}us p95 {:.1}us allocs {:.1} bytes {} large {:.1}",
        times[N / 2] as f64 / 1000.,
        times[N * 95 / 100] as f64 / 1000.,
        totals.calls as f64 / N as f64,
        totals.bytes / N,
        totals.large as f64 / N as f64
    );
}

#[test]
fn replay_and_travel_preserve_untouched_rows_and_surface() {
    for key in [Key::Snapshot, Key::History(7)] {
        let mut desk = Desktop::new(ROWS as u16, COLS as u16).unwrap();
        let mut raw = vec![
            BackmuxCell {
                width: 1,
                flags: 3,
                ..Default::default()
            };
            AREA
        ];
        let mut mask = vec![false; AREA];
        let rect = CellRect::new(0, 0, ROWS as u16, COLS as u16);
        let submit = |d: &mut Desktop, raw: &[BackmuxCell], mask: &[bool]| {
            d.revision += 1;
            let f = Frame {
                raw,
                mask,
                roles: &[],
                rows: rect.rows,
                cols: rect.cols,
                marks,
                display: None,
            };
            d.widget(&f, key, rect).unwrap();
            d.graph.commit(d.revision)
        };
        submit(&mut desk, &raw, &mask);
        let entry = &desk.layers[&key];
        let surface = entry.layer.surface();
        let session = entry.layer.session();
        let backing = entry.content.as_ptr();
        let first = desk.graph.committed_session_row_arc(session, 0).unwrap();

        raw[COLS + 5].ch = 'Z' as u32;
        mask[COLS + 6] = true;
        COUNTS.set(Some(Counts::default()));
        let update = submit(&mut desk, &raw, &mask);
        let counts = COUNTS.take().unwrap();
        assert_eq!(counts.large, 0);
        let entry = &desk.layers[&key];
        assert_eq!(entry.layer.surface(), surface);
        assert_eq!(entry.layer.session(), session);
        assert_eq!(entry.content.as_ptr(), backing);
        assert!(Arc::ptr_eq(
            &first,
            &desk.graph.committed_session_row_arc(session, 0).unwrap()
        ));
        assert_eq!(
            desk.graph.cell_at(1, 5).unwrap().glyph,
            GlyphRef::Scalar('Z')
        );
        assert!(desk
            .graph
            .cell_at(1, 6)
            .unwrap()
            .semantic
            .contains(SemanticFlags::PROTECTED_CHROME));
        assert_eq!(update.damage_runs.len(), 1);
        assert_eq!(
            update.damage_runs[0],
            DamageRun {
                row: 1,
                col_start: 5,
                col_end: 7
            }
        );
        assert!(submit(&mut desk, &raw, &mask).damage_runs.is_empty());
    }
}
