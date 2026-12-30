/// Exact `#[repr(C)]` match of `struct backmux_cell` (`include/backmux/screen.h`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackmuxCell {
    pub ch: u32,
    pub marks: u32,
    pub width: u8,
    pub attrs: u8,
    pub flags: u8,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
    pub fg_idx: u8,
    pub bg_idx: u8,
    pub link: u16,
}

pub const BACKMUX_ATTR_BOLD: u8 = 0x01;
pub const BACKMUX_ATTR_REVERSE: u8 = 0x08;

pub const BACKMUX_CELL_FG_DEFAULT: u8 = 0x01;
pub const BACKMUX_CELL_BG_DEFAULT: u8 = 0x02;
pub const BACKMUX_CELL_FG_INDEXED: u8 = 0x04;
pub const BACKMUX_CELL_BG_INDEXED: u8 = 0x08;

/// Shared by watermark blending and FluiTTY. Matches `src/console/indexed_rgb.h`.
pub(crate) fn indexed_rgb(idx: u8) -> [u8; 3] {
    const ANSI: [[u8; 3]; 16] = [
        [0x00, 0x00, 0x00],
        [0xcd, 0x31, 0x31],
        [0x0d, 0xbc, 0x79],
        [0xe5, 0xe5, 0x10],
        [0x24, 0x72, 0xc8],
        [0xbc, 0x3f, 0xbc],
        [0x11, 0xa8, 0xcd],
        [0xd8, 0xda, 0xdf],
        [0x66, 0x66, 0x66],
        [0xf1, 0x4c, 0x4c],
        [0x23, 0xd1, 0x8b],
        [0xf5, 0xf5, 0x43],
        [0x3b, 0x8e, 0xea],
        [0xd6, 0x70, 0xd6],
        [0x29, 0xb8, 0xdb],
        [0xff, 0xff, 0xff],
    ];
    const CUBE: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    if idx < 16 {
        ANSI[idx as usize]
    } else if idx < 232 {
        let v = usize::from(idx - 16);
        [CUBE[v / 36], CUBE[(v / 6) % 6], CUBE[v % 6]]
    } else {
        let g = 8 + (idx - 232) * 10;
        [g, g, g]
    }
}
