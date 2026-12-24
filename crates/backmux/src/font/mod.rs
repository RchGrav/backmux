//! Hybrid font pack (`BMF1`): O(1) 6-range + popcount Unifont index, Noto Emoji
//! 32x32 4bpp masks, and subsetted OFL monospace TrueType outlines unpacked
//! lazily through `th::decompress_zstd` (zero duplicate Zstd dependency).
mod ffi;
#[cfg(test)]
mod tests;
mod ttf;

use std::sync::OnceLock;

pub const EMOJI_PX: usize = 32;
pub const EMOJI_MASK_BYTES: usize = EMOJI_PX * EMOJI_PX / 2;

const PACK_ZST: &[u8] = include_bytes!("../../assets/font_pack.zst");

struct FontPack {
    ranges: [(u32, u32); 6],
    range_base: [usize; 6],
    wide_bits: Vec<u64>,
    wide_prefix: Vec<u16>,
    unifont_bits: Vec<u8>,
    emoji_cp: Vec<u32>,
    emoji_mask: Vec<u8>,
    ttf_bytes: Vec<u8>,
    mono_font: Option<ttf::MonoFont>,
}

static PACK: OnceLock<FontPack> = OnceLock::new();

#[inline]
fn read_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

#[inline]
fn read_u16(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

#[inline]
fn read_u64(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

impl FontPack {
    fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() < 24 || &raw[0..4] != b"BMF1" {
            return None;
        }
        let n_ranges = raw[4] as usize;
        let emoji_px = raw[5] as usize;
        if n_ranges != 6 || emoji_px != EMOJI_PX {
            return None;
        }
        let glyphs = read_u32(raw, 8)? as usize;
        let bits_len = read_u32(raw, 12)? as usize;
        let emoji_count = read_u32(raw, 16)? as usize;
        let ttf_len = read_u32(raw, 20)? as usize;

        let mut pos = 24;
        let mut ranges = [(0u32, 0u32); 6];
        let mut range_base = [0usize; 6];
        let mut base = 0usize;
        for i in 0..6 {
            let lo = read_u32(raw, pos)?;
            let hi = read_u32(raw, pos + 4)?;
            pos += 8;
            if hi < lo {
                return None;
            }
            ranges[i] = (lo, hi);
            range_base[i] = base;
            base = base.checked_add((hi - lo + 1) as usize)?;
        }
        if base != glyphs {
            return None;
        }

        let words = glyphs.div_ceil(64);
        let mut wide_bits = Vec::with_capacity(words);
        for _ in 0..words {
            wide_bits.push(read_u64(raw, pos)?);
            pos += 8;
        }
        let mut wide_prefix = Vec::with_capacity(words);
        for _ in 0..words {
            wide_prefix.push(read_u16(raw, pos)?);
            pos += 2;
        }
        let unifont_bits = raw.get(pos..pos + bits_len)?.to_vec();
        pos += bits_len;

        let mut emoji_cp = Vec::with_capacity(emoji_count);
        for _ in 0..emoji_count {
            emoji_cp.push(read_u32(raw, pos)?);
            pos += 4;
        }
        let emoji_bytes = emoji_count.checked_mul(EMOJI_MASK_BYTES)?;
        let emoji_mask = raw.get(pos..pos + emoji_bytes)?.to_vec();
        pos += emoji_bytes;

        let ttf_bytes = sanitize_ttf(raw.get(pos..pos + ttf_len)?.to_vec());
        pos += ttf_len;
        if pos != raw.len() {
            return None;
        }

        let mono_font = ttf::MonoFont::parse(&ttf_bytes);
        Some(Self {
            ranges,
            range_base,
            wide_bits,
            wide_prefix,
            unifont_bits,
            emoji_cp,
            emoji_mask,
            ttf_bytes,
            mono_font,
        })
    }

    fn slot(&self, cp: u32) -> Option<usize> {
        for (i, &(lo, hi)) in self.ranges.iter().enumerate() {
            if (lo..=hi).contains(&cp) {
                return Some(self.range_base[i] + (cp - lo) as usize);
            }
        }
        None
    }

    fn unifont_glyph(&self, cp: u32) -> Option<(&[u8], bool)> {
        let slot = self.slot(cp)?;
        let word_idx = slot >> 6;
        let bit_idx = slot & 63;
        let word = *self.wide_bits.get(word_idx)?;
        let wide = ((word >> bit_idx) & 1) != 0;
        let mask = if bit_idx == 0 { 0 } else { (1u64 << bit_idx) - 1 };
        let wide_before = usize::from(*self.wide_prefix.get(word_idx)?)
            + (word & mask).count_ones() as usize;
        let off = (slot + wide_before) * 16;
        let len = if wide { 32 } else { 16 };
        Some((self.unifont_bits.get(off..off + len)?, wide))
    }

    fn emoji_ptr(&self, cp: u32) -> Option<&[u8]> {
        let idx = self.emoji_cp.binary_search(&cp).ok()?;
        let off = idx * EMOJI_MASK_BYTES;
        self.emoji_mask.get(off..off + EMOJI_MASK_BYTES)
    }
}

fn pack() -> &'static FontPack {
    PACK.get_or_init(|| {
        let raw_len = read_u32(PACK_ZST, 0).expect("corrupt font_pack.zst header") as usize;
        let raw = th::decompress_zstd(&PACK_ZST[4..], raw_len)
            .expect("failed to decompress font_pack.zst");
        FontPack::parse(&raw).expect("invalid BMF1 font pack")
    })
}

fn ink_rows(bits: &[u8], wide: bool) -> Option<(i16, i16)> {
    let bpr = if wide { 2 } else { 1 };
    let mut top = -1i16;
    let mut bot = -1i16;
    for row in 0..16i16 {
        let start = row as usize * bpr;
        let has_ink = if wide {
            bits[start] != 0 || bits[start + 1] != 0
        } else {
            bits[start] != 0
        };
        if has_ink {
            if top < 0 {
                top = row;
            }
            bot = row;
        }
    }
    (top >= 0).then_some((top, bot))
}

pub fn unifont_glyph(cp: u32) -> Option<(&'static [u8], bool)> {
    pack().unifont_glyph(cp)
}

pub fn combining_shift(base: u32, mark: u32) -> i16 {
    let p = pack();
    let (Some((bbits, bwide)), Some((mbits, mwide))) =
        (p.unifont_glyph(base), p.unifont_glyph(mark))
    else {
        return 0;
    };
    let (Some((btop, _)), Some((_, mbot))) = (ink_rows(bbits, bwide), ink_rows(mbits, mwide))
    else {
        return 0;
    };
    if mbot >= 8 {
        return 0;
    }
    let shift = (btop - 2) - mbot;
    shift.max(0)
}

pub fn emoji_mask(cp: u32) -> Option<&'static [u8]> {
    pack().emoji_ptr(cp)
}

pub fn mono_ttf() -> &'static [u8] {
    &pack().ttf_bytes
}

/// Pad truncated Format 3.0 `post` tables (24 B -> 32 B), clear dangling
/// `WE_HAVE_INSTRUCTIONS` (`0x0100`) bits on composite glyphs whose hinting
/// bytes were stripped, and recompute SFNT checksums so Chromium OTS accepts
/// `/assets/mono.ttf`.
fn sanitize_ttf(mut ttf: Vec<u8>) -> Vec<u8> {
    if ttf.len() < 12 {
        return ttf;
    }
    let num_tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
    let (mut post, mut head, mut maxp, mut loca, mut glyf) = (None, None, None, None, None);
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        if rec + 16 > ttf.len() {
            return ttf;
        }
        let off = read_be_u32(&ttf, rec + 8) as usize;
        let len = read_be_u32(&ttf, rec + 12) as usize;
        match &ttf[rec..rec + 4] {
            b"post" => post = Some((rec, off, len)),
            b"head" => head = Some((rec, off, len)),
            b"maxp" => maxp = Some((rec, off, len)),
            b"loca" => loca = Some((rec, off, len)),
            b"glyf" => glyf = Some((rec, off, len)),
            _ => {}
        }
    }
    let mut modified = false;
    if let Some((rec, off, len)) = post {
        if (4..32).contains(&len) && off + len == ttf.len() && read_be_u32(&ttf, off) == 0x0003_0000 {
            ttf.resize(off + 32, 0);
            ttf[rec + 12..rec + 16].copy_from_slice(&32u32.to_be_bytes());
            let sum = sfnt_checksum(&ttf[off..off + 32]);
            ttf[rec + 4..rec + 8].copy_from_slice(&sum.to_be_bytes());
            modified = true;
        }
    }
    if let (Some((_, hoff, hlen)), Some((_, moff, mlen)), Some((_, loff, llen)), Some((grec, goff, glen))) =
        (head, maxp, loca, glyf)
    {
        if hlen >= 52 && mlen >= 6 && hoff + 52 <= ttf.len() && moff + 6 <= ttf.len() && goff + glen <= ttf.len() {
            let fmt = i16::from_be_bytes([ttf[hoff + 50], ttf[hoff + 51]]);
            let ng = u16::from_be_bytes([ttf[moff + 4], ttf[moff + 5]]) as usize;
            let mut glyf_changed = false;
            let loc = |idx: usize, buf: &[u8]| -> Option<usize> {
                if fmt == 1 {
                    let p = loff + idx * 4;
                    (p + 4 <= loff + llen && p + 4 <= buf.len()).then(|| read_be_u32(buf, p) as usize)
                } else {
                    let p = loff + idx * 2;
                    (p + 2 <= loff + llen && p + 2 <= buf.len())
                        .then(|| usize::from(u16::from_be_bytes([buf[p], buf[p + 1]])) * 2)
                }
            };
            for gid in 0..ng {
                let (Some(a), Some(b)) = (loc(gid, &ttf), loc(gid + 1, &ttf)) else { break };
                if b <= a || b > glen || b - a < 10 {
                    continue;
                }
                let gstart = goff + a;
                let gend = goff + b;
                if i16::from_be_bytes([ttf[gstart], ttf[gstart + 1]]) >= 0 {
                    continue;
                }
                let mut p = gstart + 10;
                let mut flagged = Vec::new();
                while p + 4 <= gend {
                    let fl = u16::from_be_bytes([ttf[p], ttf[p + 1]]);
                    if (fl & 0x0100) != 0 {
                        flagged.push(p);
                    }
                    p += 4 + if (fl & 1) != 0 { 4 } else { 2 };
                    if (fl & 8) != 0 {
                        p += 2;
                    } else if (fl & 0x40) != 0 {
                        p += 4;
                    } else if (fl & 0x80) != 0 {
                        p += 8;
                    }
                    if (fl & 0x20) == 0 {
                        break;
                    }
                }
                if !flagged.is_empty() && p + 2 > gend {
                    for fp in flagged {
                        let fl = u16::from_be_bytes([ttf[fp], ttf[fp + 1]]) & !0x0100;
                        ttf[fp..fp + 2].copy_from_slice(&fl.to_be_bytes());
                    }
                    glyf_changed = true;
                }
            }
            if glyf_changed {
                let gsum = sfnt_checksum(&ttf[goff..goff + glen]);
                ttf[grec + 4..grec + 8].copy_from_slice(&gsum.to_be_bytes());
                modified = true;
            }
        }
    }
    if modified {
        if let Some((_, hoff, _)) = head.filter(|&(_, o, _)| o + 12 <= ttf.len()) {
            ttf[hoff + 8..hoff + 12].fill(0);
            let adj = 0xB1B0_AFBAu32.wrapping_sub(sfnt_checksum(&ttf));
            ttf[hoff + 8..hoff + 12].copy_from_slice(&adj.to_be_bytes());
        }
    }
    ttf
}

#[inline]
fn read_be_u32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let (chunks, rem) = data.as_chunks::<4>();
    for c in chunks {
        sum = sum.wrapping_add(u32::from_be_bytes(*c));
    }
    if !rem.is_empty() {
        let mut tail = [0u8; 4];
        tail[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(tail));
    }
    sum
}

pub fn rasterize_vector(
    cp: u32,
    scale: u8,
    cells: u8,
    bold: bool,
    out_alpha: &mut [u8],
    out_w: u16,
    out_h: u16,
) -> bool {
    let p = pack();
    let Some(font) = p.mono_font.as_ref() else {
        return false;
    };
    font.rasterize_into(&p.ttf_bytes, cp, scale, cells, bold, out_alpha, out_w, out_h)
}
