//! Pure-Rust `GroundTruthCell` grid preserving original foreground/background
//! intent separately from compositor output.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const WHITE: Self = Self { r: 255, g: 255, b: 255 };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn is_black(self) -> bool {
        self.r == 0 && self.g == 0 && self.b == 0
    }
}

/// Five-state semantic background representation.
/// `ExplicitBlack` is NEVER equivalent to `TerminalDefault` or `Transparent`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CellBgState {
    ExplicitRgb(Rgb),
    ExplicitBlack,
    #[default]
    TerminalDefault,
    Transparent,
    Unknown,
}

impl CellBgState {
    pub fn from_rgb(rgb: Rgb) -> Self {
        if rgb.is_black() {
            Self::ExplicitBlack
        } else {
            Self::ExplicitRgb(rgb)
        }
    }

    pub fn resolved_rgb(self, default_bg: Rgb) -> Option<Rgb> {
        match self {
            Self::ExplicitRgb(c) => Some(c),
            Self::ExplicitBlack => Some(Rgb::BLACK),
            Self::TerminalDefault => Some(default_bg),
            Self::Transparent | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellAttrs(pub u8);

impl CellAttrs {
    pub const BOLD: u8 = 1 << 0;
    pub const DIM: u8 = 1 << 1;
    pub const ITALIC: u8 = 1 << 2;
    pub const UNDERLINE: u8 = 1 << 3;
    pub const REVERSE: u8 = 1 << 4;

    pub fn has(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }
}

/// Immutable application ground-truth cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroundTruthCell {
    pub ch: char,
    pub fg: Rgb,
    pub fg_is_default: bool,
    pub bg: CellBgState,
    pub attrs: CellAttrs,
}

impl Default for GroundTruthCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Rgb::new(220, 224, 232),
            fg_is_default: true,
            bg: CellBgState::TerminalDefault,
            attrs: CellAttrs(0),
        }
    }
}

/// Standalone virtual-TTY cell grid (primary + alt screen, DECSTBM scroll region).
#[derive(Clone, Debug)]
pub struct VtGrid {
    rows: usize,
    cols: usize,
    primary: Vec<GroundTruthCell>,
    alt: Vec<GroundTruthCell>,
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

impl VtGrid {
    pub fn new(rows: usize, cols: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let blank = vec![GroundTruthCell::default(); rows * cols];
        Self {
            rows,
            cols,
            primary: blank.clone(),
            alt: blank,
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

    pub fn rows(&self) -> usize { self.rows }
    pub fn cols(&self) -> usize { self.cols }
    pub fn in_alt_screen(&self) -> bool { self.in_alt }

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
            self.active_mut()[idx] = cell;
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

    pub fn put_char(&mut self, ch: char) {
        if self.cursor_col >= self.cols {
            self.cursor_col = 0;
            self.newline();
        }
        let cell = GroundTruthCell {
            ch,
            fg: self.pen_fg,
            fg_is_default: self.pen_fg_default,
            bg: self.pen_bg,
            attrs: self.pen_attrs,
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
        let buf = self.active_mut();
        for r in top..bottom {
            let src = (r + 1) * cols;
            let dst = r * cols;
            buf.copy_within(src..src + cols, dst);
        }
        for c in 0..cols {
            buf[bottom * cols + c] = GroundTruthCell::default();
        }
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
        };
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
        };
        let rows = self.rows;
        let cols = self.cols;
        match mode {
            0 => {
                self.erase_in_line(0);
                for r in (self.cursor_row + 1)..rows {
                    for c in 0..cols { self.set(r, c, blank); }
                }
            }
            1 => {
                self.erase_in_line(1);
                for r in 0..self.cursor_row {
                    for c in 0..cols { self.set(r, c, blank); }
                }
            }
            _ => {
                self.active_mut().fill(blank);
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
                self.alt.fill(GroundTruthCell::default());
            }
        }
    }

    pub fn plain_text(&self) -> String {
        let mut s = String::with_capacity(self.rows * (self.cols + 1));
        for r in 0..self.rows {
            for c in 0..self.cols {
                s.push(self.active()[r * self.cols + c].ch);
            }
            if r + 1 < self.rows {
                s.push('\n');
            }
        }
        s
    }
}
