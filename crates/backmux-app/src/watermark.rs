//! A registry icon rendered as a compact array of Braille masks.
//! Implemented in pure Blood (`blood/watermark` — zero `resvg`/`usvg`/`tiny-skia` dependency!).
mod layer;

use crate::blood_abi;

const MAX_ROWS: usize = 16;
const TOTAL_MASKS_LEN: usize = 2992;

pub(super) struct Artwork {
    pub(super) masks: Vec<Vec<u8>>,
    pub(super) natural: Option<usize>,
}

impl Artwork {
    pub(super) fn parse(svg: &str) -> Option<Self> {
        let bytes = svg.as_bytes();
        let mut flat = vec![0u8; TOTAL_MASKS_LEN];
        let mut has_natural = 0u8;
        let mut natural = 0u64;
        let rc = unsafe {
            blood_abi::bm_blood_watermark_braille_svg(
                bytes.as_ptr(),
                bytes.len(),
                flat.as_mut_ptr(),
                flat.len(),
                &mut has_natural,
                &mut natural,
            )
        };
        if rc != 0 {
            return None;
        }
        let mut masks = Vec::with_capacity(MAX_ROWS);
        let mut off = 0usize;
        for rows in 1..=MAX_ROWS {
            let len = rows * rows * 2;
            masks.push(flat[off..off + len].to_vec());
            off += len;
        }
        Some(Self {
            masks,
            natural: (has_natural != 0).then_some(natural as usize),
        })
    }

    #[cfg(test)]
    fn braille(&self, rows: usize) -> Vec<u8> {
        self.masks[rows - 1].clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dot_order_and_holes() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 4"><path fill-rule="evenodd" d="M0 0H4V4H0Z M1 1H3V3H1Z"/></svg>"#;
        let art = Artwork::parse(svg).unwrap();
        assert_eq!(art.braille(1), [255 - 16 - 32, 255 - 2 - 4]);
    }

    #[test]
    fn regular_dots_keep_spacing() {
        let mut svg = String::from(r#"<svg viewBox="0 0 8 8">"#);
        for i in 0..16 {
            svg.push_str(&format!(
                r#"<circle cx="{}" cy="{}" r="0.75"/>"#,
                2 * (i % 4) + 1,
                2 * (i / 4) + 1
            ));
        }
        svg.push_str("</svg>");
        let art = Artwork::parse(&svg).unwrap();
        assert_eq!(art.braille(2), [5; 8]);
        assert_eq!(art.braille(4), [5; 32]);
    }

    #[test]
    fn all_47_curated_harnesses_render_nonempty_braille_offline() {
        let harnesses = backmux::agent_registry::all_harnesses();
        assert_eq!(harnesses.len(), 47);
        let mut failures = Vec::new();
        for h in harnesses {
            let Some(svg) = backmux::agent_registry::embedded_harness_icon(h.id) else {
                failures.push(format!("{}: missing embedded svg", h.id));
                continue;
            };
            let Some(art) = Artwork::parse(svg) else {
                failures.push(format!("{}: Artwork::parse returned None", h.id));
                continue;
            };
            let mask = art.braille(8);
            let nonzero = mask.iter().filter(|&&b| b != 0).count();
            let all_solid = mask.iter().all(|&b| b == 255);
            if nonzero == 0 {
                failures.push(format!("{}: empty braille mask", h.id));
            } else if all_solid {
                failures.push(format!("{}: solid 100%-opaque braille box", h.id));
            }
        }
        assert!(failures.is_empty(), "SVG watermark failures:\n{}", failures.join("\n"));
    }
}
