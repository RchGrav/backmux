//! Differential ANSI frame emitter wrapped in synchronized output (`?2026`).
use crate::compositor::CompositedCell;
use std::fmt::Write;

pub struct AnsiEmitter {
    rows: usize,
    cols: usize,
    prev: Vec<CompositedCell>,
}

impl AnsiEmitter {
    pub fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            prev: Vec::new(),
        }
    }

    pub fn invalidate(&mut self) {
        self.prev.clear();
    }

    /// Emit only cells that differ from the previous frame. Returns `(ansi, emitted_count)`.
    pub fn emit(&mut self, frame: &[CompositedCell], cursor: Option<(usize, usize)>) -> (String, usize) {
        let mut out = String::new();
        let mut emitted = 0usize;
        let full = self.prev.len() != frame.len();
        let mut last_fg = None;
        let mut last_bg = None;
        let mut last_pos = None;

        let _ = out.write_str("\x1b[?2026h\x1b[?25l");
        for (idx, &cell) in frame.iter().enumerate() {
            if !full && self.prev[idx] == cell {
                continue;
            }
            let r = idx / self.cols;
            let c = idx % self.cols;
            if r >= self.rows {
                break;
            }
            if last_pos != Some((r, c)) {
                let _ = write!(out, "\x1b[{};{}H", r + 1, c + 1);
            }
            if last_fg != Some(cell.fg) {
                let _ = write!(out, "\x1b[38;2;{};{};{}m", cell.fg.r, cell.fg.g, cell.fg.b);
                last_fg = Some(cell.fg);
            }
            if last_bg != Some(cell.bg) {
                let _ = write!(out, "\x1b[48;2;{};{};{}m", cell.bg.r, cell.bg.g, cell.bg.b);
                last_bg = Some(cell.bg);
            }
            out.push(cell.ch);
            last_pos = Some((r, c + 1));
            emitted += 1;
        }
        if let Some((cr, cc)) = cursor {
            let _ = write!(out, "\x1b[{};{}H\x1b[?25h", cr + 1, cc + 1);
        }
        let _ = out.write_str("\x1b[?2026l");
        if self.prev.len() != frame.len() {
            self.prev = frame.to_vec();
        } else {
            self.prev.copy_from_slice(frame);
        }
        (out, emitted)
    }
}
