//! A registry icon rendered as a compact array of Braille masks.
//! Rasterize ordinary artwork once. For dotted artwork reconstruct the
//! silhouette before resampling so the two dot grids cannot cancel out.
mod halftone;
mod layer;

use resvg::{tiny_skia, usvg};

const RASTER: usize = 256;
const DOTS: [[u8; 2]; 4] = [[1, 8], [2, 16], [4, 32], [64, 128]];

struct Artwork {
    alpha: Vec<u8>,
    width: usize,
    height: usize,
    dots: Option<halftone::Grid>,
}

impl Artwork {
    fn parse(svg: &str) -> Option<Self> {
        // Some registry icons declare SVG 1.1. No external DTD is loaded.
        if svg.contains("<!ENTITY") {
            return None;
        }
        let options = usvg::roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 20_000,
        };
        let doc = usvg::roxmltree::Document::parse_with_options(svg, options).ok()?;
        if let Some(grid) = halftone::Grid::parse(&doc) {
            let (width, height, alpha) = grid.outline()?;
            return Some(Self {
                width,
                height,
                alpha,
                dots: Some(grid),
            });
        }
        // Registry artwork is self-contained. Never open external images.
        let options = usvg::Options {
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: Box::new(|_, _, _| None),
                resolve_string: Box::new(|_, _| None),
            },
            ..Default::default()
        };
        let tree = usvg::Tree::from_xmltree(&doc, &options).ok()?;
        let mut image = tiny_skia::Pixmap::new(RASTER as u32, RASTER as u32)?;
        let scale = RASTER as f32 / tree.size().width().max(tree.size().height());
        let mut transform = tiny_skia::Transform::from_scale(scale, scale);
        transform.tx = (RASTER as f32 - tree.size().width() * scale) / 2.;
        transform.ty = (RASTER as f32 - tree.size().height() * scale) / 2.;
        resvg::render(&tree, transform, &mut image.as_mut());
        let alpha = image.pixels().iter().map(|pixel| pixel.alpha()).collect();
        Some(Self {
            alpha,
            width: RASTER,
            height: RASTER,
            dots: None,
        })
    }

    fn braille(&self, rows: usize) -> Vec<u8> {
        let step = self.dots.as_ref().map_or(1, |dots| dots.step);
        let side = rows * 4 / step;
        let pixels = match &self.dots {
            Some(grid) if (grid.width, grid.height) == (side, side) => &grid.pixels,
            _ => &resize_box(&self.alpha, self.width, self.height, side),
        };
        let mut out = vec![0; rows * rows * 2];
        for (i, &value) in pixels.iter().enumerate() {
            if value < 128 {
                continue;
            }
            let (x, y) = (i % side * step, i / side * step);
            out[y / 4 * rows * 2 + x / 2] |= DOTS[y % 4][x % 2];
        }
        out
    }
}

// The reference uses Pillow's BOX filter. Round once on each axis.
// For a destination interval [a,b), sample source centers in (a,b].
fn resize_box(src: &[u8], width: usize, height: usize, n: usize) -> Vec<u8> {
    fn span(i: usize, len: usize, n: usize) -> std::ops::Range<usize> {
        let edge = |x| (x * len + n / 2) / n;
        let a = edge(i).min(len - 1);
        a..edge(i + 1).max(a + 1)
    }
    fn mean(values: impl ExactSizeIterator<Item = u8>) -> u8 {
        let count = values.len();
        ((values.map(usize::from).sum::<usize>() + count / 2) / count) as u8
    }
    let mut line = vec![0; n * height];
    for (row, chunk) in src.chunks_exact(width).enumerate() {
        for x in 0..n {
            line[row * n + x] = mean(chunk[span(x, width, n)].iter().copied());
        }
    }
    (0..n * n)
        .map(|i| mean(span(i / n, height, n).map(|y| line[y * n + i % n])))
        .collect()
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
