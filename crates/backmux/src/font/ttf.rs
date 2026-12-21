//! Zero-dependency TrueType (`glyf`) parser and nonzero-winding anti-aliased
//! scanline rasterizer (ported from `scripts/gen_font.py`), with bounded LRU/FIFO
//! glyph alpha caching for fast `scale >= 2` screenshot rendering.
use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, OnceLock};

const SUBROWS: usize = 8;
const CURVE_STEPS: usize = 6;
const MAX_COMPOSITE_DEPTH: u8 = 8;
const CACHE_LIMIT: usize = 1024;

#[derive(Clone, Copy)]
struct TableRef {
    off: usize,
    len: usize,
}

pub(super) struct MonoFont {
    head_long_loca: bool,
    upem: f32,
    ascent: f32,
    descent: f32,
    num_hmetrics: usize,
    num_glyphs: usize,
    hmtx: TableRef,
    loca: TableRef,
    glyf: TableRef,
    cmap: HashMap<u32, u16>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct CacheKey {
    cp: u32,
    scale: u8,
    cells: u8,
    bold: bool,
}

#[derive(Default)]
struct GlyphCache {
    map: HashMap<CacheKey, Option<Vec<u8>>>,
    order: VecDeque<CacheKey>,
}

impl GlyphCache {
    fn get(&self, key: &CacheKey) -> Option<&Option<Vec<u8>>> {
        self.map.get(key)
    }

    fn insert(&mut self, key: CacheKey, val: Option<Vec<u8>>) {
        if self.map.contains_key(&key) {
            return;
        }
        while self.order.len() >= CACHE_LIMIT {
            if let Some(old) = self.order.pop_front() {
                self.map.remove(&old);
            }
        }
        self.order.push_back(key);
        self.map.insert(key, val);
    }
}

static CACHE: OnceLock<Mutex<GlyphCache>> = OnceLock::new();

#[inline]
fn u16_be(d: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(off..off + 2)?.try_into().ok()?))
}

#[inline]
fn i16_be(d: &[u8], off: usize) -> Option<i16> {
    Some(i16::from_be_bytes(d.get(off..off + 2)?.try_into().ok()?))
}

#[inline]
fn u32_be(d: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(off..off + 4)?.try_into().ok()?))
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    on: bool,
}

impl MonoFont {
    pub(super) fn parse(d: &[u8]) -> Option<Self> {
        let num_tables = u16_be(d, 4)? as usize;
        let mut head = None;
        let mut hhea = None;
        let mut maxp = None;
        let mut hmtx = None;
        let mut loca = None;
        let mut glyf = None;
        let mut cmap_ref = None;
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            let tag = d.get(rec..rec + 4)?;
            let off = u32_be(d, rec + 8)? as usize;
            let len = u32_be(d, rec + 12)? as usize;
            if off.checked_add(len)? > d.len() {
                return None;
            }
            let r = TableRef { off, len };
            match tag {
                b"head" => head = Some(r),
                b"hhea" => hhea = Some(r),
                b"maxp" => maxp = Some(r),
                b"hmtx" => hmtx = Some(r),
                b"loca" => loca = Some(r),
                b"glyf" => glyf = Some(r),
                b"cmap" => cmap_ref = Some(r),
                _ => {}
            }
        }
        let head = head?;
        let hhea = hhea?;
        let maxp = maxp?;
        let hmtx = hmtx?;
        let loca = loca?;
        let glyf = glyf?;
        let cmap_ref = cmap_ref?;
        let upem = u16_be(d, head.off + 18)? as f32;
        if upem <= 0.0 {
            return None;
        }
        let head_long_loca = i16_be(d, head.off + 50)? == 1;
        let ascent = i16_be(d, hhea.off + 4)? as f32;
        let descent = i16_be(d, hhea.off + 6)? as f32;
        let num_hmetrics = u16_be(d, hhea.off + 34)? as usize;
        let num_glyphs = u16_be(d, maxp.off + 4)? as usize;
        if ascent <= descent || num_hmetrics == 0 || num_glyphs == 0 {
            return None;
        }
        let cmap = parse_cmap(d, cmap_ref.off)?;
        Some(Self {
            head_long_loca,
            upem,
            ascent,
            descent,
            num_hmetrics,
            num_glyphs,
            hmtx,
            loca,
            glyf,
            cmap,
        })
    }

    fn advance(&self, d: &[u8], gid: u16) -> f32 {
        let idx = (gid as usize).min(self.num_hmetrics - 1);
        u16_be(d, self.hmtx.off + idx * 4).map_or(self.upem * 0.5, f32::from)
    }

    fn glyph_range(&self, d: &[u8], gid: u16) -> Option<(usize, usize)> {
        let idx = gid as usize;
        if idx >= self.num_glyphs {
            return None;
        }
        let (a, b) = if self.head_long_loca {
            let p = self.loca.off + idx * 4;
            (u32_be(d, p)? as usize, u32_be(d, p + 4)? as usize)
        } else {
            let p = self.loca.off + idx * 2;
            ((u16_be(d, p)? as usize) * 2, (u16_be(d, p + 2)? as usize) * 2)
        };
        if b < a || b > self.glyf.len {
            return None;
        }
        Some((self.glyf.off + a, self.glyf.off + b))
    }

    fn contours(&self, d: &[u8], gid: u16, depth: u8, out: &mut Vec<Vec<Point>>) {
        if depth > MAX_COMPOSITE_DEPTH {
            return;
        }
        let Some((start, end)) = self.glyph_range(d, gid) else {
            return;
        };
        if start == end || end - start < 10 {
            return;
        }
        let Some(ncont) = i16_be(d, start) else {
            return;
        };
        let mut p = start + 10;
        if ncont >= 0 {
            let nc = ncont as usize;
            let mut ends = Vec::with_capacity(nc);
            for _ in 0..nc {
                let Some(e) = u16_be(d, p) else {
                    return;
                };
                ends.push(e as usize);
                p += 2;
            }
            let Some(ilen) = u16_be(d, p) else {
                return;
            };
            p += 2 + ilen as usize;
            let npts = ends.last().map_or(0, |&e| e + 1);
            let mut flags = Vec::with_capacity(npts);
            while flags.len() < npts {
                let Some(&f) = d.get(p) else {
                    return;
                };
                p += 1;
                flags.push(f);
                if (f & 8) != 0 {
                    let Some(&rep) = d.get(p) else {
                        return;
                    };
                    p += 1;
                    for _ in 0..rep {
                        if flags.len() < npts {
                            flags.push(f);
                        }
                    }
                }
            }
            let mut coords = [Vec::with_capacity(npts), Vec::with_capacity(npts)];
            for (axis, (short_bit, same_bit)) in [(2u8, 16u8), (4u8, 32u8)].into_iter().enumerate() {
                let mut v = 0i32;
                for &f in &flags {
                    if (f & short_bit) != 0 {
                        let Some(&delta) = d.get(p) else {
                            return;
                        };
                        p += 1;
                        v += if (f & same_bit) != 0 { delta as i32 } else { -(delta as i32) };
                    } else if (f & same_bit) == 0 {
                        let Some(delta) = i16_be(d, p) else {
                            return;
                        };
                        p += 2;
                        v += delta as i32;
                    }
                    coords[axis].push(v as f32);
                }
            }
            let mut s = 0;
            for e in ends {
                if e >= npts || e < s {
                    return;
                }
                let mut c = Vec::with_capacity(e - s + 1);
                for i in s..=e {
                    c.push(Point { x: coords[0][i], y: coords[1][i], on: (flags[i] & 1) != 0 });
                }
                out.push(c);
                s = e + 1;
            }
            return;
        }
        loop {
            let (Some(flags), Some(comp)) = (u16_be(d, p), u16_be(d, p + 2)) else {
                return;
            };
            p += 4;
            let (mut dx, mut dy) = if (flags & 1) != 0 {
                let (Some(x), Some(y)) = (i16_be(d, p), i16_be(d, p + 2)) else {
                    return;
                };
                p += 4;
                (x as f32, y as f32)
            } else {
                let (Some(&x), Some(&y)) = (d.get(p), d.get(p + 1)) else {
                    return;
                };
                p += 2;
                ((x as i8) as f32, (y as i8) as f32)
            };
            let (mut a, mut b, mut c, mut e) = (1.0f32, 0.0f32, 0.0f32, 1.0f32);
            if (flags & 8) != 0 {
                let Some(v) = i16_be(d, p) else {
                    return;
                };
                a = v as f32 / 16384.0;
                e = a;
                p += 2;
            } else if (flags & 0x40) != 0 {
                let (Some(ax), Some(ey)) = (i16_be(d, p), i16_be(d, p + 2)) else {
                    return;
                };
                a = ax as f32 / 16384.0;
                e = ey as f32 / 16384.0;
                p += 4;
            } else if (flags & 0x80) != 0 {
                let (Some(va), Some(vb), Some(vc), Some(ve)) = (
                    i16_be(d, p),
                    i16_be(d, p + 2),
                    i16_be(d, p + 4),
                    i16_be(d, p + 6),
                ) else {
                    return;
                };
                a = va as f32 / 16384.0;
                b = vb as f32 / 16384.0;
                c = vc as f32 / 16384.0;
                e = ve as f32 / 16384.0;
                p += 8;
            }
            if (flags & 2) == 0 {
                dx = 0.0;
                dy = 0.0;
            }
            let mut sub = Vec::new();
            self.contours(d, comp, depth + 1, &mut sub);
            for mut sc in sub {
                for pt in &mut sc {
                    let nx = a * pt.x + c * pt.y + dx;
                    let ny = b * pt.x + e * pt.y + dy;
                    pt.x = nx;
                    pt.y = ny;
                }
                out.push(sc);
            }
            if (flags & 0x20) == 0 {
                break;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn rasterize_into(
        &self,
        d: &[u8],
        cp: u32,
        scale: u8,
        cells: u8,
        bold: bool,
        out_alpha: &mut [u8],
        out_w: u16,
        out_h: u16,
    ) -> bool {
        let w = out_w as usize;
        let h = out_h as usize;
        let expected = w.saturating_mul(h);
        if w == 0 || h == 0 || scale == 0 || cells == 0 || out_alpha.len() < expected {
            return false;
        }
        if !self.cmap.contains_key(&cp) {
            return false;
        }
        let key = CacheKey { cp, scale, cells, bold };
        let cache = CACHE.get_or_init(|| Mutex::new(GlyphCache::default()));
        if let Some(hit) = cache.lock().unwrap().get(&key) {
            return match hit {
                Some(buf) if buf.len() == expected => {
                    out_alpha[..expected].copy_from_slice(buf);
                    true
                }
                _ => false,
            };
        }

        let Some(&gid) = self.cmap.get(&cp) else {
            return false;
        };
        let mut conts = Vec::new();
        self.contours(d, gid, 0, &mut conts);
        if conts.is_empty() {
            // Valid whitespace-like glyph in TTF; treat as empty coverage.
            let blank = vec![0u8; expected];
            out_alpha[..expected].fill(0);
            cache.lock().unwrap().insert(key, Some(blank));
            return true;
        }
        let adv = self.advance(d, gid);
        let box_h = self.ascent - self.descent;
        let cell_px_w = 8.0 * f32::from(scale);
        let sx = (cell_px_w / adv).min(h as f32 / box_h);
        let sy = sx;
        // Center horizontally in `cells * 8 * scale`, anchor baseline cleanly to Unifont grid.
        let ox = (w as f32 - adv * sx) * 0.5;
        let baseline_y = h as f32 * (self.ascent / box_h);
        let mut polys = Vec::with_capacity(conts.len());
        for c in &conts {
            let poly = flatten(c, |x, y| (ox + x * sx, baseline_y - y * sy));
            if poly.len() > 2 {
                polys.push(poly);
            }
        }
        let mut alpha = rasterize(&polys, w, h);
        if bold {
            let shift = (f32::from(scale) * 0.6).round().max(1.0) as usize;
            let orig = alpha.clone();
            for y in 0..h {
                let row = y * w;
                for x in shift..w {
                    let v = alpha[row + x].max(orig[row + x - shift]);
                    alpha[row + x] = v;
                }
            }
        }
        out_alpha[..expected].copy_from_slice(&alpha);
        cache.lock().unwrap().insert(key, Some(alpha));
        true
    }
}

fn parse_cmap(d: &[u8], base: usize) -> Option<HashMap<u32, u16>> {
    let num = u16_be(d, base + 2)? as usize;
    let mut subs = Vec::with_capacity(num);
    for i in 0..num {
        let p = base + 4 + i * 8;
        let pid = u16_be(d, p)?;
        let eid = u16_be(d, p + 2)?;
        let off = u32_be(d, p + 4)? as usize;
        subs.push((pid, eid, base + off));
    }
    let mut map = HashMap::new();
    for want in [(3u16, 10u16), (0, 4), (3, 1), (0, 3)] {
        let Some(&(_, _, o)) = subs.iter().find(|&&(p, e, _)| (p, e) == want) else {
            continue;
        };
        let fmt = u16_be(d, o)?;
        if fmt == 12 {
            let ng = u32_be(d, o + 12)? as usize;
            for g in 0..ng {
                let p = o + 16 + g * 12;
                let start = u32_be(d, p)?;
                let end = u32_be(d, p + 4)?;
                let gid = u32_be(d, p + 8)?;
                for cp in start..=end {
                    map.entry(cp).or_insert((gid + cp - start) as u16);
                }
            }
        } else if fmt == 4 {
            let segx2 = u16_be(d, o + 6)? as usize;
            let seg = segx2 / 2;
            let ends_off = o + 14;
            let starts_off = o + 16 + segx2;
            let deltas_off = starts_off + segx2;
            let ro_off = deltas_off + segx2;
            for s in 0..seg {
                let end = u16_be(d, ends_off + s * 2)? as u32;
                let start = u16_be(d, starts_off + s * 2)? as u32;
                let delta = i16_be(d, deltas_off + s * 2)? as i32;
                let range = u16_be(d, ro_off + s * 2)? as usize;
                for cp in start..=end {
                    if cp == 0xFFFF {
                        continue;
                    }
                    let gid = if range == 0 {
                        (cp as i32 + delta) as u16
                    } else {
                        let at = ro_off + s * 2 + range + (cp - start) as usize * 2;
                        let raw = u16_be(d, at)?;
                        if raw == 0 {
                            0
                        } else {
                            (raw as i32 + delta) as u16
                        }
                    };
                    if gid != 0 {
                        map.entry(cp).or_insert(gid);
                    }
                }
            }
        }
    }
    Some(map)
}

fn flatten(contour: &[Point], xf: impl Fn(f32, f32) -> (f32, f32)) -> Vec<(f32, f32)> {
    let n = contour.len();
    if n < 2 {
        return Vec::new();
    }
    let mut pts = Vec::with_capacity(n * 2);
    for i in 0..n {
        let a = contour[i];
        let b = contour[(i + 1) % n];
        pts.push(a);
        if !a.on && !b.on {
            pts.push(Point { x: (a.x + b.x) * 0.5, y: (a.y + b.y) * 0.5, on: true });
        }
    }
    let Some(k) = pts.iter().position(|q| q.on) else {
        return Vec::new();
    };
    pts.rotate_left(k);
    let mut poly = Vec::with_capacity(pts.len() * 2);
    poly.push(xf(pts[0].x, pts[0].y));
    let mut i = 1;
    let m = pts.len();
    while i <= m {
        let cur = pts[i % m];
        if cur.on {
            poly.push(xf(cur.x, cur.y));
            i += 1;
        } else {
            let p0 = pts[(i - 1) % m];
            let p2 = pts[(i + 1) % m];
            for t in 1..=CURVE_STEPS {
                let u = t as f32 / CURVE_STEPS as f32;
                let inv = 1.0 - u;
                let x = inv * inv * p0.x + 2.0 * inv * u * cur.x + u * u * p2.x;
                let y = inv * inv * p0.y + 2.0 * inv * u * cur.y + u * u * p2.y;
                poly.push(xf(x, y));
            }
            i += 2;
        }
    }
    poly
}

fn rasterize(polys: &[Vec<(f32, f32)>], w: usize, h: usize) -> Vec<u8> {
    let rows = h * SUBROWS;
    let mut crossings: Vec<Vec<(f32, i32)>> = vec![Vec::new(); rows];
    for poly in polys {
        let n = poly.len();
        for i in 0..n {
            let (mut x0, mut y0) = poly[i];
            let (mut x1, mut y1) = poly[(i + 1) % n];
            if y0 == y1 {
                continue;
            }
            let wind = if y1 > y0 { 1 } else { -1 };
            if y0 > y1 {
                std::mem::swap(&mut x0, &mut x1);
                std::mem::swap(&mut y0, &mut y1);
            }
            let first = ((y0 * SUBROWS as f32 - 0.5).floor() as i32 - 1).max(0) as usize;
            let last = ((y1 * SUBROWS as f32 + 0.5).ceil() as i32 + 1).min(rows as i32 - 1);
            if last < 0 || first > last as usize {
                continue;
            }
            let dx = x1 - x0;
            let inv_dy = 1.0 / (y1 - y0);
            for (r, row) in crossings.iter_mut().enumerate().take(last as usize + 1).skip(first) {
                let yc = (r as f32 + 0.5) / SUBROWS as f32;
                if y0 <= yc && yc < y1 {
                    row.push((x0 + (yc - y0) * dx * inv_dy, wind));
                }
            }
        }
    }
    let mut cov = vec![0.0f32; w * h];
    let step = 1.0 / SUBROWS as f32;
    let wf = w as f32;
    for (r, xs) in crossings.iter_mut().enumerate() {
        if xs.len() < 2 {
            continue;
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let line = &mut cov[(r / SUBROWS) * w..(r / SUBROWS + 1) * w];
        let mut wind = 0i32;
        for pair in xs.windows(2) {
            wind += pair[0].1;
            if wind == 0 {
                continue;
            }
            let xa = pair[0].0.max(0.0);
            let xb = pair[1].0.min(wf);
            if xb <= xa {
                continue;
            }
            let pa = xa.floor() as usize;
            let pb = (xb.floor() as usize).min(w - 1);
            if pa == pb {
                line[pa] += (xb - xa) * step;
            } else {
                line[pa] += (pa as f32 + 1.0 - xa) * step;
                for cell in &mut line[pa + 1..pb] {
                    *cell += step;
                }
                line[pb] += (xb - pb as f32) * step;
            }
        }
    }
    cov.into_iter().map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8).collect()
}
