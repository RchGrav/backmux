//! Primary terminal history stored 1:1 as captured without viewer re-wrapping.
//! Narrower viewports clip (dropping split wide pairs); wider viewports pad.
//! The child can replace history via ED3.
use crate::cell::BackmuxCell as Cell;

const WRAPPED: u8 = 0x10;

#[derive(Default)]
struct Line {
    glyphs: Vec<u32>,
    styles: Vec<(usize, Cell)>,
    end: usize,
    wrapped: bool,
}

impl Line {
    fn from_cells(cells: &[Cell]) -> Self {
        let mut line = Self {
            wrapped: cells.first().is_some_and(|c| c.flags & WRAPPED != 0),
            ..Self::default()
        };
        line.append(cells);
        line
    }
    fn append(&mut self, cells: &[Cell]) {
        for &cell in cells {
            let i = self.glyphs.len();
            self.glyphs.push(cell.ch);
            let style = Cell {
                ch: 0,
                flags: cell.flags & !WRAPPED,
                ..cell
            };
            if self.styles.last().map(|&(_, s)| s) != Some(style) {
                self.styles.push((i, style));
            }
            if cell.ch != 0
                || cell.width == 0
                || cell.flags & 2 == 0
                || cell.attrs != 0
                || cell.link != 0
            {
                self.end = i + 1;
            }
        }
        self.glyphs.truncate(self.end);
    }
    fn allocated(&self) -> usize {
        self.glyphs.capacity() * 4 + self.styles.capacity() * std::mem::size_of::<(usize, Cell)>()
    }
    fn draw(&self, out: &mut [Cell]) {
        let blank = Cell {
            width: 1,
            flags: 3,
            ..Cell::default()
        };
        out.fill(blank);
        if self.end == 0 || out.is_empty() {
            if self.wrapped && !out.is_empty() {
                out[0].flags |= WRAPPED;
            }
            return;
        }
        let copy = self.end.min(out.len());
        let mut run = 0usize;
        for (i, cell) in (0..copy).zip(out.iter_mut()) {
            while self.styles.get(run + 1).is_some_and(|&(x, _)| x <= i) {
                run += 1;
            }
            *cell = Cell {
                ch: self.glyphs[i],
                ..self.styles[run].1
            };
        }
        if copy == out.len() && out[copy - 1].width == 2 {
            out[copy - 1] = blank;
        }
        if self.wrapped {
            out[0].flags |= WRAPPED;
        }
    }
}

#[derive(Default)]
pub struct LiveRows {
    lines: Vec<Line>,
    bytes: usize,
}

impl LiveRows {
    fn push(&mut self, cells: &[Cell]) -> bool {
        let line = Line::from_cells(cells);
        self.bytes += line.allocated();
        self.lines.push(line);
        self.bytes + self.lines.capacity() * std::mem::size_of::<Line>() <= 64 * 1024 * 1024
    }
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
pub unsafe extern "C" fn bm_live_rows_count(rows: &mut LiveRows, cols: i32) -> u64 {
    if cols < 1 {
        return 0;
    }
    rows.lines.len() as u64
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_push(
    rows: &mut LiveRows,
    cols: i32,
    cells: *const Cell,
) -> bool {
    cols > 0 && rows.push(unsafe { std::slice::from_raw_parts(cells, cols as usize) })
}

#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_draw(
    rows: &LiveRows,
    top: u64,
    height: i32,
    cols: i32,
    out: *mut Cell,
) -> i32 {
    if cols < 1 || height < 1 {
        return 0;
    }
    let Some(page) = rows.lines.get(top as usize..) else {
        return 0;
    };
    let n = page.len().min(height as usize);
    if n == 0 {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(out, n * cols as usize) };
    for (line, dst) in page.iter().zip(out.chunks_exact_mut(cols as usize)) {
        line.draw(dst);
    }
    n as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_wrap_captured_rows_clip_and_pad_without_rewrapping() {
        let cell = |c: char, width| Cell {
            ch: c as u32,
            width,
            flags: 3,
            ..Cell::default()
        };
        let mut history = LiveRows::default();
        history.push(&[cell('X', 1), cell('界', 2), cell('\0', 0)]);
        let mut suffix = cell('Y', 1);
        suffix.flags |= WRAPPED;
        history.push(&[suffix, cell('Z', 1)]);
        // Row count stays 1:1 across viewport widths (no re-wrapping).
        assert_eq!(unsafe { bm_live_rows_count(&mut history, 3) }, 2);
        assert_eq!(unsafe { bm_live_rows_count(&mut history, 2) }, 2);
        assert_eq!(unsafe { bm_live_rows_count(&mut history, 5) }, 2);
        // Narrower viewport clips cleanly and drops a split wide lead at the edge.
        let mut narrow = [Cell::default(); 4];
        assert_eq!(
            unsafe { bm_live_rows_draw(&history, 0, 2, 2, narrow.as_mut_ptr()) },
            2
        );
        assert_eq!((narrow[0].ch, narrow[1].ch, narrow[1].width), ('X' as u32, 0, 1));
        assert_eq!((narrow[2].ch, narrow[3].ch), ('Y' as u32, 'Z' as u32));
        assert_ne!(narrow[2].flags & WRAPPED, 0);
        // Wider viewport pads trailing cells with default blanks.
        let mut wide = [Cell::default(); 10];
        assert_eq!(
            unsafe { bm_live_rows_draw(&history, 0, 2, 5, wide.as_mut_ptr()) },
            2
        );
        assert_eq!(
            (wide[0].ch, wide[1].ch, wide[2].ch, wide[3].ch, wide[4].ch),
            ('X' as u32, '界' as u32, 0, 0, 0)
        );
        assert_eq!((wide[5].ch, wide[6].ch, wide[7].ch), ('Y' as u32, 'Z' as u32, 0));
        assert_ne!(wide[5].flags & WRAPPED, 0);
    }
}
