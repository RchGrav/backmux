//! Port of the registry preview's halftone, trace, outline and snapping steps.
use resvg::usvg::roxmltree::Document;
use std::collections::BTreeMap;

pub(super) struct Grid {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
    pub step: usize,
}

type Point = (i32, i32);
fn delta(a: Point, b: Point) -> Point {
    (b.0 - a.0, b.1 - a.1)
}

impl Grid {
    pub fn parse(doc: &Document<'_>) -> Option<Self> {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut radius = None;
        for node in doc.descendants().filter(|n| n.is_element()) {
            if node.has_attribute("transform") {
                return None;
            }
            match node.tag_name().name() {
                "svg" | "g" | "title" | "desc" | "metadata" => continue,
                "circle" => (),
                _ => return None,
            }
            let number = |name: &str| {
                node.attribute(name)?
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
            };
            let r = number("r")?;
            if r <= 0. || radius.replace(r).is_some_and(|old| old != r) {
                return None;
            }
            xs.push(number("cx")?);
            ys.push(number("cy")?);
        }
        if xs.len() < 16 {
            return None;
        }
        let spacing = |values: &[f64]| {
            let mut axis = values.to_vec();
            axis.sort_by(f64::total_cmp);
            axis.dedup();
            let pitch = axis
                .windows(2)
                .map(|pair| pair[1] - pair[0])
                .fold(f64::INFINITY, f64::min);
            (axis[0], axis[axis.len() - 1], pitch)
        };
        let (xmin, xmax, xp) = spacing(&xs);
        let (ymin, ymax, yp) = spacing(&ys);
        let pitch = xp.min(yp);
        if !pitch.is_finite() || pitch <= 0. {
            return None;
        }
        for (axis, min) in [(&xs, xmin), (&ys, ymin)] {
            if axis.iter().any(|v| {
                let pos = (v - min) / pitch;
                (pos - pos.round()).abs() > 0.01
            }) {
                return None;
            }
        }
        let [x0, y0, w, h] = if let Some(bounds) = doc.root_element().attribute("viewBox") {
            bounds
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|v| !v.is_empty())
                .map(|v| v.parse::<f64>())
                .collect::<Result<Vec<_>, _>>()
                .ok()?
                .try_into()
                .ok()?
        } else {
            [
                xmin - pitch / 2.,
                ymin - pitch / 2.,
                xmax - xmin + pitch,
                ymax - ymin + pitch,
            ]
        };
        let width = (w / pitch).round_ties_even() as usize;
        let height = (h / pitch).round_ties_even() as usize;
        // Limit the contour raster to 2048 pixels per axis.
        if !(1..=128).contains(&width) || !(1..=128).contains(&height) {
            return None;
        }
        let mut pixels = vec![0; width * height];
        for (x, y) in xs.into_iter().zip(ys) {
            let col = ((x - x0) / pitch).floor() as i32;
            let row = ((y - y0) / pitch).floor() as i32;
            if (0..width as i32).contains(&col) && (0..height as i32).contains(&row) {
                pixels[row as usize * width + col as usize] = 255;
            }
        }
        Some(Self {
            width,
            height,
            pixels,
            step: if 2. * radius? / pitch < 0.9 { 2 } else { 1 },
        })
    }

    // Walk the outside edges clockwise. Shared interior edges are omitted.
    fn trace(&self) -> Option<Vec<Vec<Point>>> {
        let mut edges: BTreeMap<Point, Vec<Point>> = BTreeMap::new();
        let mut starts = Vec::new();
        let filled = |x: i32, y: i32| {
            x >= 0
                && y >= 0
                && x < self.width as i32
                && y < self.height as i32
                && self.pixels[y as usize * self.width + x as usize] != 0
        };
        for y in 0..self.height as i32 {
            for x in 0..self.width as i32 {
                if !filled(x, y) {
                    continue;
                }
                for (nx, ny, a, b) in [
                    (x, y - 1, (x, y), (x + 1, y)),
                    (x + 1, y, (x + 1, y), (x + 1, y + 1)),
                    (x, y + 1, (x + 1, y + 1), (x, y + 1)),
                    (x - 1, y, (x, y + 1), (x, y)),
                ] {
                    if !filled(nx, ny) {
                        let ends = edges.entry(a).or_default();
                        if ends.is_empty() {
                            starts.push(a);
                        }
                        ends.push(b);
                    }
                }
            }
        }
        let mut loops = Vec::new();
        for start in starts {
            while !edges.get(&start)?.is_empty() {
                let mut path = Vec::new();
                let mut p = start;
                loop {
                    path.push(p);
                    p = edges.get_mut(&p)?.pop()?;
                    if p == start {
                        break;
                    }
                }
                let n = path.len();
                loops.push(
                    (0..n)
                        .filter(|&i| {
                            delta(path[(i + n - 1) % n], path[i])
                                != delta(path[i], path[(i + 1) % n])
                        })
                        .map(|i| path[i])
                        .collect(),
                );
            }
        }
        Some(loops)
    }

    pub fn outline(&self) -> Option<(usize, usize, Vec<u8>)> {
        const SCALE: usize = 16;
        let (w, h) = (self.width * SCALE, self.height * SCALE);
        let mut raster = vec![0; w * h];
        for corners in self.trace()? {
            let n = corners.len();
            let mut points = Vec::new();
            let edges: Vec<_> = (0..n)
                .map(|i| {
                    let (dx, dy) = delta(corners[i], corners[(i + 1) % n]);
                    (dx.signum(), dy.signum(), (dx.abs() + dy.abs()) as f32)
                })
                .collect();
            let turn = |i: usize| {
                let (ax, ay, _) = edges[(i + n - 1) % n];
                let (bx, by, _) = edges[i % n];
                ax * by - ay * bx
            };
            // Smooth a unit stair between opposite turns. Keep real corners sharp.
            let stair = |i: usize| edges[i % n].2 == 1. && turn(i) != turn(i + 1);
            let soft = |i| stair(i + n - 1) || stair(i);
            for (i, &(x, y)) in corners.iter().enumerate() {
                let (dx, dy, len) = edges[i];
                let reach = (len / 2.).min(1.5);
                let first = if soft(i) { reach } else { 0. };
                let last = if soft(i + 1) { len - reach } else { len };
                let point = |d: f32| {
                    (
                        (x as f32 + dx as f32 * d) * SCALE as f32,
                        (y as f32 + dy as f32 * d) * SCALE as f32,
                    )
                };
                points.push(point(first));
                if last > first {
                    points.push(point(last));
                }
            }
            fill_contour(&mut raster, w, h, &points);
        }
        Some((w, h, raster))
    }
}

// Pillow fills both ends of each span, including horizontal edges.
// Combine contours by parity to preserve holes in the silhouette.
fn fill_contour(image: &mut [u8], w: usize, h: usize, points: &[(f32, f32)]) {
    let mut scan = vec![Vec::new(); h];
    let mut horizontal = Vec::new();
    for (&(x0, y0), &(x1, y1)) in points.iter().zip(points.iter().cycle().skip(1)) {
        let low = y0.min(y1) as usize;
        let high = y0.max(y1) as usize;
        if low == high {
            horizontal.push((low, x0.min(x1) as usize, x0.max(x1) as usize));
        } else {
            for (y, line) in scan.iter_mut().enumerate().take(high).skip(low) {
                line.push(x0 + (y as f32 - y0) * (x1 - x0) / (y1 - y0));
            }
        }
    }
    let mut spans = horizontal;
    for (y, line) in scan.iter_mut().enumerate() {
        line.sort_by(f32::total_cmp);
        for edge in line.as_chunks::<2>().0 {
            spans.push((y, edge[0].round() as usize, (edge[1] - 0.5).ceil() as usize));
        }
    }
    spans.sort_unstable();
    let mut end = 0;
    for (y, left, right) in spans {
        let start = (y * w + left).max(end);
        let limit = y * w + (right + 1).min(w);
        if y < h && start < limit {
            for pixel in &mut image[start..limit] {
                *pixel ^= 255;
            }
            end = limit;
        }
    }
}
