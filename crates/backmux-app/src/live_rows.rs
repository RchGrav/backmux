//! Primary terminal history stored 1:1 as captured without viewer re-wrapping.
//! Narrower viewports clip (dropping split wide pairs); wider viewports pad.
//! The child can replace history via ED3.
use crate::cell::BackmuxCell as Cell;
use std::collections::VecDeque;
use std::rc::Rc;

const WRAPPED: u8 = 0x10;
const MAX_LIVE_LINES: usize = 32_768;
const MAX_LIVE_BYTES: usize = 32 * 1024 * 1024;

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

#[derive(Clone, Default)]
pub struct LiveRows {
    lines: VecDeque<Rc<Line>>,
    bytes: usize,
    evicted_total: u64,
}

impl LiveRows {
    fn push(&mut self, cells: &[Cell]) -> bool {
        let line = Line::from_cells(cells);
        self.bytes += line.allocated();
        self.lines.push_back(Rc::new(line));
        while self.lines.len() > MAX_LIVE_LINES
            || (self.bytes > MAX_LIVE_BYTES && self.lines.len() > 1)
        {
            if let Some(old) = self.lines.pop_front() {
                self.bytes = self.bytes.saturating_sub(old.allocated());
                self.evicted_total += 1;
            }
        }
        true
    }
}

#[no_mangle]
pub extern "C" fn bm_live_rows_new() -> *mut LiveRows {
    Box::into_raw(Box::default())
}

// Selection pins only the immutable rows, even if the pane subsequently evicts them.
#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_snapshot(rows: &LiveRows) -> *mut LiveRows {
    Box::into_raw(Box::new(rows.clone()))
}

// The archive can lag by an entire burst. Find its last displaced row
// in the ring, checking the preceding rows to disambiguate repeated text.
// Compare glyphs at display width, ignoring differences in palette encoding.
#[no_mangle]
pub unsafe extern "C" fn bm_live_rows_overlap(
    rows: &LiveRows,
    cells: *const Cell,
    height: i32,
    cols: i32,
    limit: u64,
) -> u64 {
    if height <= 0 || cols <= 0 || cells.is_null() {
        return 0;
    }
    let n = (height as usize) * (cols as usize);
    let page = unsafe { std::slice::from_raw_parts(cells, n) };
    let max = rows.lines.len().min(limit as usize);
    for end in (1..=max).rev() {
        let mut matches = true;
        for (i, row) in page.rchunks_exact(cols as usize).take(end).enumerate() {
            let line = &rows.lines[end - i - 1];
            if !row.iter().enumerate().all(|(x, cell)| {
                let ch = line.glyphs.get(x).copied().unwrap_or(0);
                cell.ch == ch || matches!((cell.ch, ch), (0, 32) | (32, 0))
            }) {
                matches = false;
                break;
            }
        }
        if matches {
            return end as u64;
        }
    }
    0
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
pub unsafe extern "C" fn bm_live_rows_evicted(rows: *const LiveRows) -> u64 {
    if rows.is_null() {
        return 0;
    }
    unsafe { (*rows).evicted_total }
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
    let top = top as usize;
    if top >= rows.lines.len() {
        return 0;
    }
    let n = (rows.lines.len() - top).min(height as usize);
    if n == 0 {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(out, n * cols as usize) };
    for (line, dst) in rows
        .lines
        .iter()
        .skip(top)
        .take(n)
        .zip(out.chunks_exact_mut(cols as usize))
    {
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

    #[test]
    fn ring_buffer_evicts_oldest_lines_within_line_and_byte_caps() {
        let mut history = LiveRows::default();
        let total = MAX_LIVE_LINES + 50;
        for i in 0..total {
            let label = format!("L{i:05}");
            let row: Vec<Cell> = label
                .chars()
                .map(|c| Cell {
                    ch: c as u32,
                    width: 1,
                    flags: 3,
                    ..Cell::default()
                })
                .collect();
            assert!(history.push(&row));
        }
        assert_eq!(history.lines.len(), MAX_LIVE_LINES);
        assert!(history.bytes <= MAX_LIVE_BYTES);
        assert_eq!(history.evicted_total, 50);
        // Oldest kept line is L00050; newest is L32817.
        let mut first = [Cell::default(); 6];
        assert_eq!(unsafe { bm_live_rows_draw(&history, 0, 1, 6, first.as_mut_ptr()) }, 1);
        let first_str: String = first.iter().map(|c| char::from_u32(c.ch).unwrap_or(' ')).collect();
        assert_eq!(first_str, "L00050");

        // Now push wide rows until the byte budget triggers eviction below MAX_LIVE_LINES.
        let mut byte_ring = LiveRows::default();
        let wide_row: Vec<Cell> = (0..1024)
            .map(|i| Cell {
                ch: ('A' as u32) + (i % 26),
                width: 1,
                flags: 3,
                fg: [(i & 0xff) as u8, 0, 0],
                ..Cell::default()
            })
            .collect();
        for _ in 0..1200 {
            assert!(byte_ring.push(&wide_row));
        }
        assert!(byte_ring.lines.len() < MAX_LIVE_LINES);
        assert!(byte_ring.bytes <= MAX_LIVE_BYTES);
        assert!(byte_ring.evicted_total > 0);
    }
}
