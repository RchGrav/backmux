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

#[test]
fn mono_ttf_has_valid_post_table_and_checksum() {
    let ttf = mono_ttf();
    let num_tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
    let mut post = None;
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        if &ttf[rec..rec + 4] == b"post" {
            let off = read_be_u32(ttf, rec + 8) as usize;
            let len = read_be_u32(ttf, rec + 12) as usize;
            post = Some((off, len));
        }
    }
    let (off, len) = post.expect("missing post table");
    assert!(len >= 32, "post table too short: {len}");
    assert!(off + len <= ttf.len(), "post table out of bounds");
    assert_eq!(sfnt_checksum(ttf), 0xB1B0_AFBA, "invalid SFNT whole-font checksum");

    // Verify no composite glyph carries WE_HAVE_INSTRUCTIONS (0x0100) past glyph EOF.
    let mut tbl = std::collections::HashMap::new();
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        tbl.insert(&ttf[rec..rec + 4], (read_be_u32(ttf, rec + 8) as usize, read_be_u32(ttf, rec + 12) as usize));
    }
    let (loff, _) = tbl[&b"loca"[..]];
    let (goff, _) = tbl[&b"glyf"[..]];
    let (moff, _) = tbl[&b"maxp"[..]];
    let ng = u16::from_be_bytes([ttf[moff + 4], ttf[moff + 5]]) as usize;
    for gid in 0..ng {
        let a = read_be_u32(ttf, loff + gid * 4) as usize;
        let b = read_be_u32(ttf, loff + (gid + 1) * 4) as usize;
        if b - a < 10 { continue; }
        let g = &ttf[goff + a..goff + b];
        if i16::from_be_bytes([g[0], g[1]]) >= 0 { continue; }
        let (mut p, mut has_instr) = (10usize, false);
        while p + 4 <= g.len() {
            let fl = u16::from_be_bytes([g[p], g[p + 1]]);
            if (fl & 0x0100) != 0 { has_instr = true; }
            p += 4 + if (fl & 1) != 0 { 4 } else { 2 };
            if (fl & 8) != 0 { p += 2; } else if (fl & 0x40) != 0 { p += 4; } else if (fl & 0x80) != 0 { p += 8; }
            if (fl & 0x20) == 0 { break; }
        }
        assert!(!has_instr || p + 2 <= g.len(), "composite glyph {gid} has dangling WE_HAVE_INSTRUCTIONS");
    }
}
