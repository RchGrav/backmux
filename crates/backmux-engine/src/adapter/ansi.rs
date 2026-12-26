//! Differential ANSI frame emitter wrapped in synchronized output (`?2026`).
//!
//! Supports O(1) idle return via `emit_dirty`, slice-compared full `emit` without
//! redundant `copy_from_slice`, SGR `CellAttrs` emission, combining suffixes,
//! wide-cell continuations, and direct ASCII decimal formatting (no `core::fmt`).
use crate::compositor::CompositedCell;
use crate::vt::{CellAttrs, CellBitset, Rgb};

pub struct AnsiEmitter {
    rows: usize,
    cols: usize,
    prev: Vec<CompositedCell>,
    last_cursor: Option<(usize, usize)>,
    last_out_cap: usize,
}

impl AnsiEmitter {
    pub fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            prev: Vec::new(),
            last_cursor: None,
            last_out_cap: 256,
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

        let mut st = EmitState::with_capacity(self.last_out_cap);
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
                let cell = &frame[idx];
                if &self.prev[idx] == cell {
                    continue;
                }
                self.prev[idx] = cell.clone();
                if emit_one(&mut st, self.cols, idx, cell) {
                    emitted += 1;
                }
            }
        }

        let res = finish_emit(&mut st, cursor, &mut self.last_cursor, emitted);
        if res.0.capacity() > self.last_out_cap && res.0.capacity() <= 262_144 {
            self.last_out_cap = res.0.capacity();
        }
        res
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
        let mut st = EmitState::with_capacity(self.last_out_cap);
        let max_cells = self.rows.saturating_mul(self.cols).min(frame.len());
        let mut emitted = 0usize;

        if full {
            for (idx, cell) in frame[..max_cells].iter().enumerate() {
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
                for (idx, cell) in frame.iter().enumerate().take(end).skip(base) {
                    if &self.prev[idx] == cell {
                        continue;
                    }
                    self.prev[idx] = cell.clone();
                    if emit_one(&mut st, self.cols, idx, cell) {
                        emitted += 1;
                    }
                }
                base = end;
            }
        }

        let res = finish_emit(&mut st, cursor, &mut self.last_cursor, emitted);
        if res.0.capacity() > self.last_out_cap && res.0.capacity() <= 262_144 {
            self.last_out_cap = res.0.capacity();
        }
        res
    }
}

struct EmitState {
    out: String,
    started: bool,
    last_fg: Option<Rgb>,
    last_bg: Option<Rgb>,
    last_attrs: Option<CellAttrs>,
    last_pos: Option<(usize, usize)>,
    cap_hint: usize,
}

impl EmitState {
    fn with_capacity(cap_hint: usize) -> Self {
        Self {
            out: String::new(),
            started: false,
            last_fg: None,
            last_bg: None,
            last_attrs: None,
            last_pos: None,
            cap_hint: cap_hint.max(256),
        }
    }

    #[inline]
    fn ensure_started(&mut self) {
        if !self.started {
            self.started = true;
            self.out.reserve(self.cap_hint);
            self.out.push_str("\x1b[?2026h\x1b[?25l");
        }
    }
}

#[inline]
fn push_usize(out: &mut String, mut v: usize) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    // SAFETY: `buf[i..]` contains strictly ASCII digits `'0'..='9'`.
    out.push_str(unsafe { std::str::from_utf8_unchecked(&buf[i..]) });
}

#[inline]
fn push_u8(out: &mut String, v: u8) {
    if v >= 100 {
        let h = v / 100;
        let rem = v % 100;
        let buf = [b'0' + h, b'0' + rem / 10, b'0' + rem % 10];
        out.push_str(unsafe { std::str::from_utf8_unchecked(&buf) });
    } else if v >= 10 {
        let buf = [b'0' + v / 10, b'0' + v % 10];
        out.push_str(unsafe { std::str::from_utf8_unchecked(&buf) });
    } else {
        out.push((b'0' + v) as char);
    }
}

#[inline]
fn push_cursor_pos(out: &mut String, row_0: usize, col_0: usize) {
    out.push_str("\x1b[");
    push_usize(out, row_0 + 1);
    out.push(';');
    push_usize(out, col_0 + 1);
    out.push('H');
}

#[inline]
fn push_rgb(out: &mut String, prefix: &str, c: Rgb) {
    out.push_str(prefix);
    push_u8(out, c.r);
    out.push(';');
    push_u8(out, c.g);
    out.push(';');
    push_u8(out, c.b);
    out.push('m');
}

fn emit_one(st: &mut EmitState, cols: usize, idx: usize, cell: &CompositedCell) -> bool {
    if cell.width == 0 {
        return false;
    }
    st.ensure_started();
    let r = idx / cols;
    let c = idx % cols;
    if st.last_pos != Some((r, c)) {
        push_cursor_pos(&mut st.out, r, c);
    }
    if st.last_attrs != Some(cell.attrs) {
        st.out.push_str("\x1b[0");
        if cell.attrs.has(CellAttrs::BOLD) {
            st.out.push_str(";1");
        }
        if cell.attrs.has(CellAttrs::DIM) {
            st.out.push_str(";2");
        }
        if cell.attrs.has(CellAttrs::ITALIC) {
            st.out.push_str(";3");
        }
        if cell.attrs.has(CellAttrs::UNDERLINE) {
            st.out.push_str(";4");
        }
        if cell.attrs.has(CellAttrs::REVERSE) {
            st.out.push_str(";7");
        }
        st.out.push('m');
        st.last_attrs = Some(cell.attrs);
        st.last_fg = None;
        st.last_bg = None;
    }
    if st.last_fg != Some(cell.fg) {
        push_rgb(&mut st.out, "\x1b[38;2;", cell.fg);
        st.last_fg = Some(cell.fg);
    }
    if st.last_bg != Some(cell.bg) {
        push_rgb(&mut st.out, "\x1b[48;2;", cell.bg);
        st.last_bg = Some(cell.bg);
    }
    st.out.push(cell.ch);
    if let Some(marks) = &cell.combining {
        st.out.push_str(marks);
    }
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
        st.out.push_str("\x1b[0m");
    }
    if let Some((cr, cc)) = cursor {
        push_cursor_pos(&mut st.out, cr, cc);
        st.out.push_str("\x1b[?25h");
    }
    st.out.push_str("\x1b[?2026l");
    *last_cursor = cursor;
    (std::mem::take(&mut st.out), emitted)
}
