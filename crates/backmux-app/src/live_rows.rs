//! Primary terminal rows since the program explicitly erased scrollback.
//! Physical wraps belong to the terminal at the width the program repainted.
use crate::cell::BackmuxCell as Cell;

struct Row {
    glyphs: Box<[u32]>,
    styles: Box<[(usize, Cell)]>,
}

impl Row {
    fn capture(cells: &[Cell]) -> Self {
        let mut runs = Vec::new();
        let mut glyphs = Vec::with_capacity(cells.len());
        for (i, &cell) in cells.iter().enumerate() {
            glyphs.push(cell.ch);
            let style = Cell { ch: 0, ..cell };
            if runs.last().map(|&(_, s)| s) != Some(style) {
                runs.push((i, style));
            }
        }
        Self {
            glyphs: glyphs.into_boxed_slice(),
            styles: runs.into_boxed_slice(),
        }
    }

    fn draw(&self, out: &mut [Cell]) {
        let mut runs = self.styles.iter().peekable();
        let mut style = Cell::default();
        for (i, cell) in out.iter_mut().enumerate() {
            if runs.peek().is_some_and(|r| r.0 == i) {
                style = runs.next().unwrap().1;
            }
            *cell = match self.glyphs.get(i) {
                Some(&ch) => Cell { ch, ..style },
                None => Cell {
                    width: 1,
                    flags: 3,
                    ..Cell::default()
                },
            };
        }
    }
}

#[derive(Default)]
pub struct LiveRows {
    rows: Vec<Row>,
    bytes: usize,
}

#[no_mangle]
pub extern "C" fn bm_live_rows_new() -> *mut LiveRows {
    Box::into_raw(Box::default())
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_free(rows: *mut LiveRows) {
    if !rows.is_null() {
        drop(unsafe { Box::from_raw(rows) });
    }
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_count(rows: &LiveRows) -> u64 {
    rows.rows.len() as u64
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_push(
    rows: &mut LiveRows,
    cols: i32,
    cells: *const Cell,
) -> bool {
    let row = Row::capture(unsafe { std::slice::from_raw_parts(cells, cols as usize) });
    rows.bytes += std::mem::size_of::<Row>()
        + std::mem::size_of_val(&*row.glyphs)
        + std::mem::size_of_val(&*row.styles);
    // Fall back to the existing archive path instead of growing without bound.
    if rows.bytes > 64 * 1024 * 1024 {
        return false;
    }
    rows.rows.push(row);
    true
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_draw(
    rows: &LiveRows,
    top: u64,
    height: i32,
    cols: i32,
    out: *mut Cell,
) -> i32 {
    let Some(page) = rows.rows.get(top as usize..) else {
        return 0;
    };
    let n = page.len().min(height as usize);
    let out = unsafe { std::slice::from_raw_parts_mut(out, n * cols as usize) };
    for (row, line) in page.iter().zip(out.chunks_exact_mut(cols as usize)) {
        row.draw(line);
    }
    n as i32
}
