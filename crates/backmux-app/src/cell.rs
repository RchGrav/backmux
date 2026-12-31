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

/// Shared by watermark blending and FluiTTY. Delegated to Blood (`backmux.watermark.indexed_rgb`).
pub(crate) fn indexed_rgb(idx: u8) -> [u8; 3] {
    let packed = unsafe { crate::blood_abi::bm_blood_indexed_rgb(idx) };
    [
        ((packed >> 16) & 0xff) as u8,
        ((packed >> 8) & 0xff) as u8,
        (packed & 0xff) as u8,
    ]
}
