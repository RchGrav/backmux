//! C ABI bridge for the hybrid font pack (`crates/backmux/include/backmux_font.h`).
use std::slice;

/// Copy Unifont bitmap bytes into `out_bits` (16 bytes for narrow, 32 for wide).
///
/// # Safety
/// `out_bits` must be writable for 32 bytes; `out_wide` must be writable for 1 byte when non-null.
#[no_mangle]
pub unsafe extern "C" fn bm_font_unifont_glyph(
    cp: u32,
    out_bits: *mut u8,
    out_wide: *mut u8,
) -> bool {
    if out_bits.is_null() {
        return false;
    }
    let Some((bits, wide)) = super::unifont_glyph(cp) else {
        return false;
    };
    let dst = slice::from_raw_parts_mut(out_bits, 32);
    dst.fill(0);
    dst[..bits.len()].copy_from_slice(bits);
    if !out_wide.is_null() {
        *out_wide = u8::from(wide);
    }
    true
}

#[no_mangle]
pub extern "C" fn bm_font_combining_shift(base: u32, mark: u32) -> i16 {
    super::combining_shift(base, mark)
}

/// Return a static pointer to the 512-byte 32x32 4bpp Noto Emoji mask, or null if absent.
#[no_mangle]
pub extern "C" fn bm_font_emoji_ptr(cp: u32) -> *const u8 {
    super::emoji_mask(cp).map_or(std::ptr::null(), |m| m.as_ptr())
}

/// Rasterize `cp` using the subsetted OFL monospace TrueType outlines into `out_alpha`.
///
/// # Safety
/// `out_alpha` must be writable for `out_w * out_h` bytes when non-null.
#[no_mangle]
pub unsafe extern "C" fn bm_font_rasterize_vector(
    cp: u32,
    scale: u8,
    cells: u8,
    bold: u8,
    out_alpha: *mut u8,
    out_w: u16,
    out_h: u16,
) -> bool {
    if out_alpha.is_null() {
        return false;
    }
    let len = usize::from(out_w).saturating_mul(usize::from(out_h));
    if len == 0 {
        return false;
    }
    let buf = slice::from_raw_parts_mut(out_alpha, len);
    super::rasterize_vector(cp, scale, cells, bold != 0, buf, out_w, out_h)
}
