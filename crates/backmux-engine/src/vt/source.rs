//! Core VT cell types, 5-state background semantics, `CellBitset` dirty
//! tracking, Unicode display width, and the host-pluggable `TerminalSource` trait.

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellAttrs(pub u8);

impl CellAttrs {
    pub const BOLD: u8 = 1 << 0;
    pub const DIM: u8 = 1 << 1;
    pub const ITALIC: u8 = 1 << 2;
    pub const UNDERLINE: u8 = 1 << 3;
    pub const REVERSE: u8 = 1 << 4;

    #[inline]
    pub fn has(self, flag: u8) -> bool {
        (self.0 & flag) != 0
    }
}

/// Compact cell-indexed dirty bitset for O(words) idle checks and sparse iteration.
#[derive(Clone, Debug, Default)]
pub struct CellBitset {
    len: usize,
    words: Vec<u64>,
    any_set: bool,
}

impl CellBitset {
    pub fn new(len: usize) -> Self {
        Self {
            len,
            words: vec![0u64; len.div_ceil(64)],
            any_set: false,
        }
    }

    #[inline]
    pub fn len(&self) -> usize { self.len }
    #[inline]
    pub fn is_empty(&self) -> bool { self.len == 0 }
    #[inline]
    pub fn any(&self) -> bool { self.any_set }
    #[inline]
    pub fn words(&self) -> &[u64] { &self.words }

    #[inline]
    pub fn mark(&mut self, idx: usize) {
        if idx < self.len {
            let w = idx / 64;
            let b = idx % 64;
            self.words[w] |= 1u64 << b;
            self.any_set = true;
        }
    }

    pub fn mark_range(&mut self, lo: usize, hi_excl: usize) {
        let lo = lo.min(self.len);
        let hi = hi_excl.min(self.len);
        if lo >= hi {
            return;
        }
        let w0 = lo / 64;
        let w1 = (hi - 1) / 64;
        if w0 == w1 {
            let mask = (!0u64 << (lo % 64)) & (!0u64 >> (63 - ((hi - 1) % 64)));
            self.words[w0] |= mask;
        } else {
            self.words[w0] |= !0u64 << (lo % 64);
            for w in (w0 + 1)..w1 {
                self.words[w] = !0u64;
            }
            self.words[w1] |= !0u64 >> (63 - ((hi - 1) % 64));
        }
        self.any_set = true;
    }

    pub fn fill_all(&mut self) {
        if self.len == 0 {
            return;
        }
        let full = self.len / 64;
        for w in &mut self.words[..full] {
            *w = !0u64;
        }
        let rem = self.len % 64;
        if rem > 0 {
            self.words[full] = (1u64 << rem) - 1;
        }
        self.any_set = true;
    }

    #[inline]
    pub fn clear(&mut self) {
        if self.any_set {
            self.words.fill(0);
            self.any_set = false;
        }
    }

    #[inline]
    pub fn is_set(&self, idx: usize) -> bool {
        if idx >= self.len {
            return false;
        }
        (self.words[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    pub fn or_words(&mut self, other: &[u64]) {
        let n = self.words.len().min(other.len());
        let mut any = self.any_set;
        for (i, &v) in other.iter().enumerate().take(n) {
            if v != 0 {
                self.words[i] |= v;
                any = true;
            }
        }
        let rem = self.len % 64;
        if rem > 0 && !self.words.is_empty() {
            let last = self.words.len() - 1;
            self.words[last] &= (1u64 << rem) - 1;
        }
        self.any_set = any;
    }

    pub fn for_each_set(&self, mut f: impl FnMut(usize)) {
        if !self.any_set {
            return;
        }
        for (wi, &word) in self.words.iter().enumerate() {
            let mut w = word;
            let base = wi * 64;
            while w != 0 {
                let idx = base + w.trailing_zeros() as usize;
                if idx >= self.len {
                    return;
                }
                f(idx);
                w &= w - 1;
            }
        }
    }
}

/// Terminal display width for a Unicode scalar value (`0`, `1`, or `2`).
pub fn char_display_width(ch: char) -> u8 {
    let cp = ch as u32;
    if cp < 0x20 || (0x7F..0xA0).contains(&cp) {
        return 0;
    }
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0x3099..=0x309A
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0x3247
            | 0x3250..=0x4DBF
            | 0x4E00..=0xA4C6
            | 0xA960..=0xA97C
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6B
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Immutable application ground-truth cell.
/// `width`: `1` normal cell, `2` wide lead cell, `0` wide continuation cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroundTruthCell {
    pub ch: char,
    pub fg: Rgb,
    pub fg_is_default: bool,
    pub bg: CellBgState,
    pub attrs: CellAttrs,
    pub width: u8,
}

impl Default for GroundTruthCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: Rgb::new(220, 224, 232),
            fg_is_default: true,
            bg: CellBgState::TerminalDefault,
            attrs: CellAttrs(0),
            width: 1,
        }
    }
}

/// Authoritative terminal grid interface so hosts (e.g. Backmux's `PinotVt`)
/// can feed the compositor directly without going through `VtParser`.
pub trait TerminalSource {
    fn combining(&self, _row: usize, _col: usize) -> Option<std::sync::Arc<str>> { None }
    fn source_id(&self) -> u64;
    fn generation(&self) -> u64;
    fn rows(&self) -> usize;
    fn cols(&self) -> usize;
    fn default_fg(&self) -> Rgb;
    fn default_bg(&self) -> Rgb;
    fn cell(&self, row: usize, col: usize) -> Option<GroundTruthCell>;
    fn dirty_words(&self) -> Option<&[u64]> {
        None
    }
}
