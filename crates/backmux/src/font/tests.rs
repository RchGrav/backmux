use super::*;

#[test]
fn font_pack_decodes_all_dense_slots_and_assets() {
    let p = pack();
    let total: usize = p.ranges.iter().map(|&(lo, hi)| (hi - lo + 1) as usize).sum();
    assert_eq!(total, 61_821);
    assert!(p.unifont_glyph(b'A' as u32).is_some_and(|(b, w)| b.len() == 16 && !w));
    assert!(p.unifont_glyph(0x6F22).is_some_and(|(b, w)| b.len() == 32 && w)); // 漢
    assert!(p.unifont_glyph(0x1F680).is_some()); // 🚀
    assert!(p.unifont_glyph(0x001F).is_none()); // C0 control excluded
    assert_eq!(p.emoji_cp.len(), 1_073);
    assert!(p.emoji_ptr(0x1F680).is_some_and(|m| m.len() == EMOJI_MASK_BYTES));
    assert!(p.ttf_bytes.len() > 50_000);
    assert!(p.mono_font.is_some());
}

#[test]
fn combining_shift_lowers_acute_above_lowercase_e() {
    let shift = combining_shift(b'e' as u32, 0x0301);
    assert!(shift > 0 && shift < 10, "unexpected shift: {shift}");
    assert_eq!(combining_shift(b'e' as u32, 0x0327), 0); // cedilla below stays put
}

#[test]
fn vector_rasterizer_anti_aliases_ascii_and_falls_back_on_cjk() {
    let mut alpha = vec![0u8; 16 * 32];
    assert!(rasterize_vector(b'A' as u32, 2, 1, false, &mut alpha, 16, 32));
    assert!(alpha.contains(&255));
    assert!(alpha.iter().any(|&v| v > 0 && v < 255), "expected anti-aliased edge pixels");
    let mut bold = vec![0u8; 16 * 32];
    assert!(rasterize_vector(b'A' as u32, 2, 1, true, &mut bold, 16, 32));
    let reg_sum: u32 = alpha.iter().map(|&v| u32::from(v)).sum();
    let bold_sum: u32 = bold.iter().map(|&v| u32::from(v)).sum();
    assert!(bold_sum > reg_sum, "expected bold glyph to carry more ink");
    // CJK is intentionally excluded from the monospace subset so Unifont handles it.
    let mut cjk = vec![0u8; 32 * 32];
    assert!(!rasterize_vector(0x6F22, 2, 2, false, &mut cjk, 32, 32));
}
