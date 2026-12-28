//! Standalone virtual-TTY cell grid (primary + alt screen, DECSTBM scroll
//! region, wide/combining handling, and `CellBitset` dirty tracking).
use super::source::{
    char_display_width, CellAttrs, CellBitset, CellBgState, GroundTruthCell, Rgb, TerminalSource,
};
use crate::AtomicU64;
use std::sync::atomic::Ordering;

static NEXT_VT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub struct VtGrid {
    id: u64,
    generation: u64,
    rows: usize,
    cols: usize,
    marks: [std::collections::BTreeMap<usize, std::sync::Arc<str>>; 2],
    primary: Vec<GroundTruthCell>,
    alt: Vec<GroundTruthCell>,
    dirty: CellBitset,
    in_alt: bool,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub cursor_visible: bool,
    pub scroll_top: usize,
    pub scroll_bottom: usize,
    pub pen_fg: Rgb,
    pub pen_fg_default: bool,
    pub pen_bg: CellBgState,
    pub pen_attrs: CellAttrs,
    pub default_fg: Rgb,
    pub default_bg: Rgb,
}

impl Clone for VtGrid {
    fn clone(&self) -> Self {
        Self {
            id: NEXT_VT_ID.fetch_add(1, Ordering::Relaxed),
            generation: self.generation,
            rows: self.rows,
            cols: self.cols,
            marks: self.marks.clone(),
            primary: self.primary.clone(),
            alt: self.alt.clone(),
            dirty: self.dirty.clone(),
            in_alt: self.in_alt,
            cursor_row: self.cursor_row,
            cursor_col: self.cursor_col,
            cursor_visible: self.cursor_visible,
            scroll_top: self.scroll_top,
            scroll_bottom: self.scroll_bottom,
            pen_fg: self.pen_fg,
            pen_fg_default: self.pen_fg_default,
            pen_bg: self.pen_bg,
            pen_attrs: self.pen_attrs,
            default_fg: self.default_fg,
            default_bg: self.default_bg,
        }
    }
}

impl VtGrid {
    pub fn new(rows: usize, cols: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let total = rows * cols;
        let blank = vec![GroundTruthCell::default(); total];
        Self {
            id: NEXT_VT_ID.fetch_add(1, Ordering::Relaxed),
            generation: 1,
            rows,
            cols,
            marks: Default::default(),
            primary: blank.clone(),
            alt: blank,
            dirty: CellBitset::new(total),
            in_alt: false,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            pen_fg: Rgb::new(220, 224, 232),
            pen_fg_default: true,
            pen_bg: CellBgState::TerminalDefault,
            pen_attrs: CellAttrs(0),
            default_fg: Rgb::new(220, 224, 232),
            default_bg: Rgb::new(18, 22, 28),
        }
    }

    pub fn id(&self) -> u64 { self.id }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn rows(&self) -> usize { self.rows }
    pub fn cols(&self) -> usize { self.cols }
    pub fn in_alt_screen(&self) -> bool { self.in_alt }
    pub fn dirty_cells(&self) -> &CellBitset { &self.dirty }

    pub fn clear_dirty(&mut self) {
        self.dirty.clear();
    }

    pub fn mark_all_dirty(&mut self) {
        self.dirty.fill_all();
        self.generation = self.generation.wrapping_add(1);
    }

    fn active_mut(&mut self) -> &mut [GroundTruthCell] {
        if self.in_alt { &mut self.alt } else { &mut self.primary }
    }

    fn active(&self) -> &[GroundTruthCell] {
        if self.in_alt { &self.alt } else { &self.primary }
    }

    pub fn get(&self, row: usize, col: usize) -> Option<&GroundTruthCell> {
        if row < self.rows && col < self.cols {
            self.active().get(row * self.cols + col)
        } else {
            None
        }
    }

    pub fn set(&mut self, row: usize, col: usize, cell: GroundTruthCell) {
        if row < self.rows && col < self.cols {
            let idx = row * self.cols + col;
            let removed = self.marks[self.in_alt as usize].remove(&idx).is_some();
            let buf = self.active_mut();
            if removed || buf[idx] != cell {
                buf[idx] = cell;
                self.dirty.mark(idx);
                self.generation = self.generation.wrapping_add(1);
            }
        }
    }

    pub fn cells(&self) -> &[GroundTruthCell] {
        self.active()
    }

    pub fn reset_pen(&mut self) {
        self.pen_fg = self.default_fg;
        self.pen_fg_default = true;
        self.pen_bg = CellBgState::TerminalDefault;
        self.pen_attrs = CellAttrs(0);
    }

    fn clear_wide_partner(&mut self, row: usize, col: usize) {
        let Some(existing) = self.get(row, col).copied() else {
            return;
        };
        let blank = GroundTruthCell {
            ch: ' ',
            fg: existing.fg,
            fg_is_default: existing.fg_is_default,
            bg: existing.bg,
            attrs: existing.attrs,
            width: 1,
        };
        if existing.width == 2 && col + 1 < self.cols {
            self.set(row, col + 1, blank);
        } else if existing.width == 0 && col > 0 {
            self.set(row, col - 1, blank);
        }
    }

    pub fn put_char(&mut self, ch: char) {
        let w = char_display_width(ch);
        if w == 0 {
            if ch.is_control() { return; }
            if self.cursor_col > 0 && self.cursor_col <= self.cols && self.cursor_row < self.rows {
                let mut idx = self.cursor_row * self.cols + self.cursor_col - 1;
                if self.active()[idx].width == 0 && self.cursor_col > 1 { idx -= 1; }
                let marks = &mut self.marks[self.in_alt as usize];
                let mut suffix = marks.get(&idx).map_or_else(String::new, |m| m.to_string());
                suffix.push(ch);
                marks.insert(idx, suffix.into());
                self.dirty.mark(idx);
                self.generation = self.generation.wrapping_add(1);
            }
            return;
        }
        if self.cursor_col >= self.cols {
            self.cursor_col = 0;
            self.newline();
        }
        if w == 2 {
            if self.cols < 2 {
                self.put_char(' ');
                return;
            }
            if self.cursor_col + 1 >= self.cols {
                self.clear_wide_partner(self.cursor_row, self.cursor_col);
                let pad = GroundTruthCell {
                    ch: ' ',
                    fg: self.pen_fg,
                    fg_is_default: self.pen_fg_default,
                    bg: self.pen_bg,
                    attrs: self.pen_attrs,
                    width: 1,
                };
                self.set(self.cursor_row, self.cursor_col, pad);
                self.cursor_col = 0;
                self.newline();
            }
            self.clear_wide_partner(self.cursor_row, self.cursor_col);
            self.clear_wide_partner(self.cursor_row, self.cursor_col + 1);
            let lead = GroundTruthCell {
                ch,
                fg: self.pen_fg,
                fg_is_default: self.pen_fg_default,
                bg: self.pen_bg,
                attrs: self.pen_attrs,
                width: 2,
            };
            let cont = GroundTruthCell {
                ch: ' ',
                fg: self.pen_fg,
                fg_is_default: self.pen_fg_default,
                bg: self.pen_bg,
                attrs: self.pen_attrs,
                width: 0,
            };
            self.set(self.cursor_row, self.cursor_col, lead);
            self.set(self.cursor_row, self.cursor_col + 1, cont);
            self.cursor_col += 2;
            return;
        }
        self.clear_wide_partner(self.cursor_row, self.cursor_col);
        let cell = GroundTruthCell {
            ch,
            fg: self.pen_fg,
            fg_is_default: self.pen_fg_default,
            bg: self.pen_bg,
            attrs: self.pen_attrs,
            width: 1,
        };
        self.set(self.cursor_row, self.cursor_col, cell);
        self.cursor_col += 1;
    }

    pub fn newline(&mut self) {
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(self.scroll_top, self.scroll_bottom);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    pub fn scroll_up_region(&mut self, top: usize, bottom: usize) {
        let cols = self.cols;
        let bottom = bottom.min(self.rows - 1);
        if top >= bottom {
            return;
        }
        let marks = &mut self.marks[self.in_alt as usize];
        if !marks.is_empty() {
            let mut region = marks.split_off(&(top * cols));
            marks.append(&mut region.split_off(&((bottom + 1) * cols)));
            for (idx, suffix) in region {
                if idx >= (top + 1) * cols { marks.insert(idx - cols, suffix); }
            }
        }
        let buf = self.active_mut();
        for r in top..bottom {
            let src = (r + 1) * cols;
            let dst = r * cols;
            buf.copy_within(src..src + cols, dst);
        }
        for c in 0..cols {
            buf[bottom * cols + c] = GroundTruthCell::default();
        }
        self.dirty.mark_range(top * cols, (bottom + 1) * cols);
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn erase_in_line(&mut self, mode: u16) {
        let r = self.cursor_row;
        let (start, end) = match mode {
            0 => (self.cursor_col.min(self.cols), self.cols),
            1 => (0, (self.cursor_col + 1).min(self.cols)),
            _ => (0, self.cols),
        };
        let blank = GroundTruthCell {
            ch: ' ',
            fg: self.default_fg,
            fg_is_default: true,
            bg: self.pen_bg,
            attrs: CellAttrs(0),
            width: 1,
        };
        if start < end {
            self.clear_wide_partner(r, start);
            self.clear_wide_partner(r, end - 1);
        }
        for c in start..end {
            self.set(r, c, blank);
        }
    }

    pub fn erase_in_display(&mut self, mode: u16) {
        let blank = GroundTruthCell {
            ch: ' ',
            fg: self.default_fg,
            fg_is_default: true,
            bg: self.pen_bg,
            attrs: CellAttrs(0),
            width: 1,
        };
        let rows = self.rows;
        let cols = self.cols;
        match mode {
            0 => {
                self.erase_in_line(0);
                for r in (self.cursor_row + 1)..rows {
                    for c in 0..cols {
                        self.set(r, c, blank);
                    }
                }
            }
            1 => {
                self.erase_in_line(1);
                for r in 0..self.cursor_row {
                    for c in 0..cols {
                        self.set(r, c, blank);
                    }
                }
            }
            _ => {
                self.marks[self.in_alt as usize].clear();
                self.active_mut().fill(blank);
                self.dirty.fill_all();
                self.generation = self.generation.wrapping_add(1);
            }
        }
    }

    pub fn set_alt_screen(&mut self, on: bool) {
        if self.in_alt != on {
            self.in_alt = on;
            self.cursor_row = 0;
            self.cursor_col = 0;
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
            if on {
                self.marks[1].clear();
                self.alt.fill(GroundTruthCell::default());
            }
            self.dirty.fill_all();
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn plain_text(&self) -> String {
        let mut s = String::with_capacity(self.rows * (self.cols + 1));
        for r in 0..self.rows {
            for c in 0..self.cols {
                let cell = self.active()[r * self.cols + c];
                if cell.width != 0 {
                    s.push(cell.ch);
                    if let Some(m) = self.combining(r, c) { s.push_str(&m); }
                }
            }
            if r + 1 < self.rows {
                s.push('\n');
            }
        }
        s
    }
}

impl TerminalSource for VtGrid {
    fn source_id(&self) -> u64 { self.id }
    fn generation(&self) -> u64 { self.generation }
    fn rows(&self) -> usize { self.rows }
    fn cols(&self) -> usize { self.cols }
    fn default_fg(&self) -> Rgb { self.default_fg }
    fn default_bg(&self) -> Rgb { self.default_bg }
    fn cell(&self, row: usize, col: usize) -> Option<GroundTruthCell> {
        self.get(row, col).copied()
    }
    fn combining(&self, row: usize, col: usize) -> Option<std::sync::Arc<str>> {
        self.marks[self.in_alt as usize].get(&(row * self.cols + col)).cloned()
    }
    fn dirty_words(&self) -> Option<&[u64]> {
        Some(self.dirty.words())
    }
}
