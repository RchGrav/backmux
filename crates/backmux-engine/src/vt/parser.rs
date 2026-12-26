//! Pure-Rust streaming ANSI / VT escape sequence parser feeding `VtGrid`.
//!
//! Handles arbitrary chunk boundaries for multi-byte UTF-8 sequences and
//! properly consumes OSC (`ESC ] ... BEL/ST`), DCS/PM/APC/SOS (`... ST`),
//! and `ESC` intermediate sequences without leaking bytes to the visible grid.
use super::grid::VtGrid;
use super::source::{CellAttrs, CellBgState, Rgb};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Esc,
    EscIntermediate,
    Csi,
    Osc,
    OscEsc,
    IgnoreStr,
    IgnoreStrEsc,
}

const ANSI_16: [Rgb; 16] = [
    Rgb::new(0, 0, 0),       Rgb::new(205, 49, 49),   Rgb::new(13, 188, 121),  Rgb::new(229, 229, 16),
    Rgb::new(36, 114, 200),  Rgb::new(188, 63, 188),  Rgb::new(17, 168, 205),  Rgb::new(229, 229, 229),
    Rgb::new(102, 102, 102), Rgb::new(241, 76, 76),   Rgb::new(35, 209, 139),  Rgb::new(245, 245, 67),
    Rgb::new(59, 142, 234),  Rgb::new(214, 112, 214), Rgb::new(41, 184, 219), Rgb::new(255, 255, 255),
];

pub fn xterm_256_to_rgb(idx: u8) -> Rgb {
    if idx < 16 {
        return ANSI_16[idx as usize];
    }
    if idx >= 232 {
        let g = 8 + (idx - 232) * 10;
        return Rgb::new(g, g, g);
    }
    let i = idx - 16;
    let map = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
    Rgb::new(map(i / 36), map((i / 6) % 6), map(i % 6))
}

#[derive(Default)]
pub struct VtParser {
    state: State,
    csi_buf: Vec<u8>,
    utf8_buf: [u8; 4],
    utf8_len: u8,
    utf8_need: u8,
}

impl VtParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, grid: &mut VtGrid, bytes: &[u8]) {
        for &b in bytes {
            match self.state {
                State::Ground => self.feed_ground_byte(grid, b),
                State::Esc => self.feed_esc_byte(grid, b),
                State::EscIntermediate => {
                    if (0x30..=0x7E).contains(&b) || b == 0x18 || b == 0x1A {
                        self.state = State::Ground;
                    }
                }
                State::Csi => {
                    if (0x40..=0x7E).contains(&b) {
                        let seq = std::mem::take(&mut self.csi_buf);
                        self.dispatch_csi(grid, &seq, b as char);
                        self.state = State::Ground;
                    } else if b == 0x18 || b == 0x1A {
                        self.csi_buf.clear();
                        self.state = State::Ground;
                    } else if b == 0x1B {
                        self.csi_buf.clear();
                        self.state = State::Esc;
                    } else if self.csi_buf.len() < 64 && b < 0x80 {
                        self.csi_buf.push(b);
                    }
                }
                State::Osc => match b {
                    0x07 | 0x18 | 0x1A => self.state = State::Ground,
                    0x1B => self.state = State::OscEsc,
                    _ => {}
                },
                State::OscEsc => {
                    if b == b'\\' {
                        self.state = State::Ground;
                    } else if b == 0x1B {
                        self.state = State::OscEsc;
                    } else if b == 0x07 || b == 0x18 || b == 0x1A {
                        self.state = State::Ground;
                    } else {
                        self.state = State::Osc;
                    }
                }
                State::IgnoreStr => match b {
                    0x18 | 0x1A => self.state = State::Ground,
                    0x1B => self.state = State::IgnoreStrEsc,
                    _ => {}
                },
                State::IgnoreStrEsc => {
                    if b == b'\\' {
                        self.state = State::Ground;
                    } else if b == 0x1B {
                        self.state = State::IgnoreStrEsc;
                    } else if b == 0x18 || b == 0x1A {
                        self.state = State::Ground;
                    } else {
                        self.state = State::IgnoreStr;
                    }
                }
            }
        }
    }

    fn feed_esc_byte(&mut self, grid: &mut VtGrid, b: u8) {
        match b {
            b'[' => {
                self.csi_buf.clear();
                self.state = State::Csi;
            }
            b']' => self.state = State::Osc,
            b'P' | b'^' | b'_' | b'X' => self.state = State::IgnoreStr,
            0x20..=0x2F => self.state = State::EscIntermediate,
            b'c' => {
                grid.reset_pen();
                grid.erase_in_display(2);
                grid.cursor_row = 0;
                grid.cursor_col = 0;
                self.state = State::Ground;
            }
            _ => self.state = State::Ground,
        }
    }

    fn feed_ground_byte(&mut self, grid: &mut VtGrid, b: u8) {
        // Streaming UTF-8 continuation bytes.
        if self.utf8_need > 0 {
            if (b & 0xC0) == 0x80 {
                let len = self.utf8_len as usize;
                self.utf8_buf[len] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_need {
                    let s = std::str::from_utf8(&self.utf8_buf[..self.utf8_len as usize]);
                    self.utf8_len = 0;
                    self.utf8_need = 0;
                    if let Ok(text) = s {
                        for ch in text.chars() {
                            grid.put_char(ch);
                        }
                    } else {
                        grid.put_char('\u{FFFD}');
                    }
                }
                return;
            }
            // Interrupted incomplete sequence: emit replacement and reprocess `b`.
            self.utf8_len = 0;
            self.utf8_need = 0;
            grid.put_char('\u{FFFD}');
        }

        if b < 0x80 {
            match b {
                0x1B => self.state = State::Esc,
                b'\r' => grid.cursor_col = 0,
                b'\n' => grid.newline(),
                0x08 => grid.cursor_col = grid.cursor_col.saturating_sub(1),
                b'\t' => {
                    let next = ((grid.cursor_col / 8) + 1) * 8;
                    grid.cursor_col = next.min(grid.cols() - 1);
                }
                0x20..=0x7E => grid.put_char(b as char),
                _ => {}
            }
            return;
        }

        // Start of a multi-byte UTF-8 sequence.
        let need = if (0xC2..=0xDF).contains(&b) {
            2
        } else if (0xE0..=0xEF).contains(&b) {
            3
        } else if (0xF0..=0xF4).contains(&b) {
            4
        } else {
            grid.put_char('\u{FFFD}');
            return;
        };
        self.utf8_buf[0] = b;
        self.utf8_len = 1;
        self.utf8_need = need;
    }

    fn dispatch_csi(&self, grid: &mut VtGrid, raw: &[u8], final_ch: char) {
        let private = raw.first() == Some(&b'?');
        let slice = if private { &raw[1..] } else { raw };
        let s = std::str::from_utf8(slice).unwrap_or("");
        let params: Vec<u16> = if s.is_empty() {
            Vec::new()
        } else {
            s.split(';').map(|p| p.parse::<u16>().unwrap_or(0)).collect()
        };
        let p0 = |def: u16| params.first().copied().filter(|&v| v != 0).unwrap_or(def);

        if private {
            if matches!(final_ch, 'h' | 'l') {
                let on = final_ch == 'h';
                for &p in &params {
                    match p {
                        25 => grid.cursor_visible = on,
                        1049 | 47 | 1047 => grid.set_alt_screen(on),
                        _ => {}
                    }
                }
            }
            return;
        }

        match final_ch {
            'H' | 'f' => {
                let r = p0(1).saturating_sub(1) as usize;
                let c = params
                    .get(1)
                    .copied()
                    .filter(|&v| v != 0)
                    .unwrap_or(1)
                    .saturating_sub(1) as usize;
                grid.cursor_row = r.min(grid.rows() - 1);
                grid.cursor_col = c.min(grid.cols() - 1);
            }
            'A' => grid.cursor_row = grid.cursor_row.saturating_sub(p0(1) as usize),
            'B' => grid.cursor_row = (grid.cursor_row + p0(1) as usize).min(grid.rows() - 1),
            'C' => grid.cursor_col = (grid.cursor_col + p0(1) as usize).min(grid.cols() - 1),
            'D' => grid.cursor_col = grid.cursor_col.saturating_sub(p0(1) as usize),
            'J' => grid.erase_in_display(params.first().copied().unwrap_or(0)),
            'K' => grid.erase_in_line(params.first().copied().unwrap_or(0)),
            'r' => {
                let top = p0(1).saturating_sub(1) as usize;
                let bot = params
                    .get(1)
                    .copied()
                    .filter(|&v| v != 0)
                    .unwrap_or(grid.rows() as u16)
                    .saturating_sub(1) as usize;
                if top < bot && bot < grid.rows() {
                    grid.scroll_top = top;
                    grid.scroll_bottom = bot;
                }
                grid.cursor_row = 0;
                grid.cursor_col = 0;
            }
            'm' => apply_sgr(grid, if params.is_empty() { &[0] } else { &params }),
            _ => {}
        }
    }
}

fn apply_sgr(grid: &mut VtGrid, params: &[u16]) {
    let mut i = 0;
    while i < params.len() {
        match params[i] {
            0 => grid.reset_pen(),
            1 => grid.pen_attrs.0 |= CellAttrs::BOLD,
            2 => grid.pen_attrs.0 |= CellAttrs::DIM,
            3 => grid.pen_attrs.0 |= CellAttrs::ITALIC,
            4 => grid.pen_attrs.0 |= CellAttrs::UNDERLINE,
            7 => grid.pen_attrs.0 |= CellAttrs::REVERSE,
            22 => grid.pen_attrs.0 &= !(CellAttrs::BOLD | CellAttrs::DIM),
            23 => grid.pen_attrs.0 &= !CellAttrs::ITALIC,
            24 => grid.pen_attrs.0 &= !CellAttrs::UNDERLINE,
            27 => grid.pen_attrs.0 &= !CellAttrs::REVERSE,
            30..=37 => {
                grid.pen_fg = ANSI_16[(params[i] - 30) as usize];
                grid.pen_fg_default = false;
            }
            90..=97 => {
                grid.pen_fg = ANSI_16[(params[i] - 90 + 8) as usize];
                grid.pen_fg_default = false;
            }
            39 => {
                grid.pen_fg = grid.default_fg;
                grid.pen_fg_default = true;
            }
            40 => grid.pen_bg = CellBgState::ExplicitBlack,
            41..=47 => grid.pen_bg = CellBgState::ExplicitRgb(ANSI_16[(params[i] - 40) as usize]),
            100..=107 => {
                grid.pen_bg = CellBgState::ExplicitRgb(ANSI_16[(params[i] - 100 + 8) as usize])
            }
            49 => grid.pen_bg = CellBgState::TerminalDefault,
            38 => {
                if params.get(i + 1) == Some(&5) && i + 2 < params.len() {
                    grid.pen_fg = xterm_256_to_rgb(params[i + 2] as u8);
                    grid.pen_fg_default = false;
                    i += 2;
                } else if params.get(i + 1) == Some(&2) && i + 4 < params.len() {
                    grid.pen_fg = Rgb::new(
                        params[i + 2] as u8,
                        params[i + 3] as u8,
                        params[i + 4] as u8,
                    );
                    grid.pen_fg_default = false;
                    i += 4;
                }
            }
            48 => {
                if params.get(i + 1) == Some(&5) && i + 2 < params.len() {
                    grid.pen_bg = CellBgState::from_rgb(xterm_256_to_rgb(params[i + 2] as u8));
                    i += 2;
                } else if params.get(i + 1) == Some(&2) && i + 4 < params.len() {
                    let c = Rgb::new(
                        params[i + 2] as u8,
                        params[i + 3] as u8,
                        params[i + 4] as u8,
                    );
                    grid.pen_bg = CellBgState::from_rgb(c);
                    i += 4;
                }
            }
            _ => {}
        }
        i += 1;
    }
}
