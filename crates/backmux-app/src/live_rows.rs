//! Primary terminal history. Store soft wraps as a single line and index
//! the visible slices once per width. The child can replace it via ED3.
use crate::cell::BackmuxCell as Cell;

const WRAPPED: u8 = 0x10;

#[derive(Default)]
struct Line {
    glyphs: Vec<u32>,
    styles: Vec<(usize, Cell)>,
    end: usize,
}

impl Line {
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
    }
    fn allocated(&self) -> usize {
        self.glyphs.capacity() * 4 + self.styles.capacity() * std::mem::size_of::<(usize, Cell)>()
    }
    fn style(&self, col: usize) -> Cell {
        self.styles[self.styles.partition_point(|&(i, _)| i <= col) - 1].1
    }
    fn next(&self, start: usize, width: usize) -> usize {
        let end = (start + width).min(self.end);
        if width > 1 && end < self.end && self.style(end).width == 0 {
            end - 1
        } else {
            end
        }
    }
    fn draw(&self, start: usize, out: &mut [Cell]) {
        let mut run = self.styles.partition_point(|&(i, _)| i <= start) - 1;
        let end = self.next(start, out.len());
        out.fill(Cell {
            width: 1,
            flags: 3,
            ..Cell::default()
        });
        for (i, cell) in (start..end).zip(out.iter_mut()) {
            if self.styles.get(run + 1).is_some_and(|&(x, _)| x == i) {
                run += 1;
            }
            *cell = Cell {
                ch: self.glyphs[i],
                ..self.styles[run].1
            };
        }
        if start != 0 {
            out[0].flags |= WRAPPED;
        }
    }
}

#[derive(Default)]
pub struct LiveRows {
    lines: Vec<Line>,
    bytes: usize,
    width: usize,
    indexed: usize,
    offsets: Vec<(u32, u32)>,
}

impl LiveRows {
    fn push(&mut self, cells: &[Cell]) -> bool {
        if self.lines.is_empty() || cells[0].flags & WRAPPED == 0 {
            self.lines.push(Line::default());
        } else if self.indexed == self.lines.len() {
            self.indexed -= 1;
            while self
                .offsets
                .last()
                .is_some_and(|&(id, _)| id as usize == self.indexed)
            {
                self.offsets.pop();
            }
        }
        let line = self.lines.last_mut().unwrap();
        self.bytes -= line.allocated();
        line.append(cells);
        self.bytes += line.allocated();
        self.bytes + self.lines.capacity() * std::mem::size_of::<Line>() <= 64 * 1024 * 1024
    }
    fn layout(&mut self, width: usize) -> usize {
        if width != self.width {
            self.offsets.clear();
            self.width = width;
            self.indexed = 0;
        }
        for id in self.indexed..self.lines.len() {
            let line = &self.lines[id];
            let mut start = 0;
            loop {
                self.offsets.push((id as u32, start as u32));
                start = line.next(start, width);
                if start >= line.end {
                    break;
                }
            }
        }
        self.indexed = self.lines.len();
        self.offsets.len()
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
    rows.layout(cols as usize) as u64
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
    if cols < 1 || cols as usize != rows.width || height < 1 {
        return 0;
    }
    let Some(page) = rows.offsets.get(top as usize..) else {
        return 0;
    };
    let n = page.len().min(height as usize);
    if n == 0 {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(out, n * cols as usize) };
    for (&(id, start), line) in page.iter().zip(out.chunks_exact_mut(cols as usize)) {
        rows.lines[id as usize].draw(start as usize, line);
    }
    n as i32
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wide_character_and_continuation_survive_width_roundtrip() {
        let cell = |c: char, width| Cell {
            ch: c as u32,
            width,
            flags: 3,
            ..Cell::default()
        };
        let mut history = LiveRows::default();
        history.push(&[cell('X', 1), cell('界', 2), cell('\0', 0)]);
        assert_eq!(history.layout(3), 1);
        let mut suffix = cell('Y', 1);
        suffix.flags |= WRAPPED;
        history.push(&[suffix, cell('Z', 1)]);
        assert_eq!(history.layout(2), 3);
        assert_eq!(history.offsets, [(0, 0), (0, 1), (0, 3)]);
        let mut out = [Cell::default(); 6];
        unsafe {
            bm_live_rows_draw(&history, 0, 3, 2, out.as_mut_ptr());
        }
        assert_eq!((out[2].ch, out[4].ch), ('界' as u32, 'Y' as u32));
        assert_ne!(out[4].flags & WRAPPED, 0);
        assert_eq!(history.layout(5), 1);
        assert_eq!(history.layout(3), 2);
    }
}
