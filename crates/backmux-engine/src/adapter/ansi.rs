//! Differential ANSI frame emitter wrapped in synchronized output (`?2026`).
//!
//! Supports O(1) idle return via `emit_dirty`, slice-compared full `emit` without
//! redundant `copy_from_slice`, SGR `CellAttrs` emission, and wide-cell continuations.
use crate::compositor::CompositedCell;
use crate::vt::{CellAttrs, CellBitset, Rgb};
use std::fmt::Write;

pub struct AnsiEmitter {
    rows: usize,
    cols: usize,
    prev: Vec<CompositedCell>,
    last_cursor: Option<(usize, usize)>,
}

impl AnsiEmitter {
    pub fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            prev: Vec::new(),
            last_cursor: None,
        }
    }

    pub fn invalidate(&mut self) {
        self.prev.clear();
        self.last_cursor = None;
    }

    /// Emit only cells marked in `dirty`. Returns `(String::new(), 0)` in O(1)
    /// when `dirty` is empty and the cursor has not changed.
    pub fn emit_dirty(
        &mut self,
        frame: &[CompositedCell],
        dirty: &CellBitset,
        cursor: Option<(usize, usize)>,
    ) -> (String, usize) {
        if self.prev.len() != frame.len() {
            return self.emit(frame, cursor);
        }
        if !dirty.any() && cursor == self.last_cursor {
            return (String::new(), 0);
        }

        let mut st = EmitState::default();
        let max_cells = self.rows.saturating_mul(self.cols).min(frame.len());
        let mut emitted = 0usize;

        for (wi, &word) in dirty.words().iter().enumerate() {
            let mut w = word;
            let base = wi * 64;
            while w != 0 {
                let idx = base + w.trailing_zeros() as usize;
                w &= w - 1;
                if idx >= max_cells {
                    break;
                }
                let cell = frame[idx];
                if self.prev[idx] == cell {
                    continue;
                }
                self.prev[idx] = cell;
                if emit_one(&mut st, self.cols, idx, cell) {
                    emitted += 1;
                }
            }
        }

        finish_emit(&mut st, cursor, &mut self.last_cursor, emitted)
    }

    /// Emit only cells that differ from the previous frame without copying unchanged slices.
    pub fn emit(
        &mut self,
        frame: &[CompositedCell],
        cursor: Option<(usize, usize)>,
    ) -> (String, usize) {
        let full = self.prev.len() != frame.len();
        if full {
            self.prev = frame.to_vec();
        }
        let mut st = EmitState::default();
        let max_cells = self.rows.saturating_mul(self.cols).min(frame.len());
        let mut emitted = 0usize;

        if full {
            for (idx, &cell) in frame[..max_cells].iter().enumerate() {
                if emit_one(&mut st, self.cols, idx, cell) {
                    emitted += 1;
                }
            }
        } else {
            let mut base = 0usize;
            while base < max_cells {
                let end = (base + 64).min(max_cells);
                if self.prev[base..end] == frame[base..end] {
                    base = end;
                    continue;
                }
                for (idx, &cell) in frame.iter().enumerate().take(end).skip(base) {
                    if self.prev[idx] == cell {
                        continue;
                    }
                    self.prev[idx] = cell;
                    if emit_one(&mut st, self.cols, idx, cell) {
                        emitted += 1;
                    }
                }
                base = end;
            }
        }

        finish_emit(&mut st, cursor, &mut self.last_cursor, emitted)
    }
}

#[derive(Default)]
struct EmitState {
    out: String,
    started: bool,
    last_fg: Option<Rgb>,
    last_bg: Option<Rgb>,
    last_attrs: Option<CellAttrs>,
    last_pos: Option<(usize, usize)>,
}

impl EmitState {
    fn ensure_started(&mut self) {
        if !self.started {
            self.started = true;
            let _ = self.out.write_str("\x1b[?2026h\x1b[?25l");
        }
    }
}

fn emit_one(st: &mut EmitState, cols: usize, idx: usize, cell: CompositedCell) -> bool {
    if cell.width == 0 {
        return false;
    }
    st.ensure_started();
    let r = idx / cols;
    let c = idx % cols;
    if st.last_pos != Some((r, c)) {
        let _ = write!(st.out, "\x1b[{};{}H", r + 1, c + 1);
    }
    if st.last_attrs != Some(cell.attrs) {
        let _ = st.out.write_str("\x1b[0");
        if cell.attrs.has(CellAttrs::BOLD) {
            let _ = st.out.write_str(";1");
        }
        if cell.attrs.has(CellAttrs::DIM) {
            let _ = st.out.write_str(";2");
        }
        if cell.attrs.has(CellAttrs::ITALIC) {
            let _ = st.out.write_str(";3");
        }
        if cell.attrs.has(CellAttrs::UNDERLINE) {
            let _ = st.out.write_str(";4");
        }
        if cell.attrs.has(CellAttrs::REVERSE) {
            let _ = st.out.write_str(";7");
        }
        st.out.push('m');
        st.last_attrs = Some(cell.attrs);
        st.last_fg = None;
        st.last_bg = None;
    }
    if st.last_fg != Some(cell.fg) {
        let _ = write!(st.out, "\x1b[38;2;{};{};{}m", cell.fg.r, cell.fg.g, cell.fg.b);
        st.last_fg = Some(cell.fg);
    }
    if st.last_bg != Some(cell.bg) {
        let _ = write!(st.out, "\x1b[48;2;{};{};{}m", cell.bg.r, cell.bg.g, cell.bg.b);
        st.last_bg = Some(cell.bg);
    }
    st.out.push(cell.ch);
    let advance = if cell.width == 2 { 2 } else { 1 };
    st.last_pos = Some((r, c + advance));
    true
}

fn finish_emit(
    st: &mut EmitState,
    cursor: Option<(usize, usize)>,
    last_cursor: &mut Option<(usize, usize)>,
    emitted: usize,
) -> (String, usize) {
    let cursor_changed = cursor != *last_cursor;
    if !st.started && !cursor_changed {
        return (String::new(), 0);
    }
    st.ensure_started();
    if st.last_attrs.is_some_and(|a| a.0 != 0) {
        let _ = st.out.write_str("\x1b[0m");
    }
    if let Some((cr, cc)) = cursor {
        let _ = write!(st.out, "\x1b[{};{}H\x1b[?25h", cr + 1, cc + 1);
    }
    let _ = st.out.write_str("\x1b[?2026l");
    *last_cursor = cursor;
    (std::mem::take(&mut st.out), emitted)
}
