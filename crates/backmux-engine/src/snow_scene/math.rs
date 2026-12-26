//! Core numerical helpers, deterministic RNG, debris shape descriptor,
//! and non-consuming SGR mouse escape parser for `snow_scene`.
use std::f64::consts::PI;

pub trait SnowRng {
    /// Uniform sample in `[0, 1)`.
    fn next_f64(&mut self) -> f64;
}

/// Fast deterministic SplitMix64 PRNG for live scenes.
#[derive(Clone, Debug)]
pub struct SplitMixSnowRng(u64);

impl SplitMixSnowRng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }
}

impl SnowRng for SplitMixSnowRng {
    #[inline]
    fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

/// Constant RNG matching Appendix B `verify.cjs` (`Math.random = () => 0.5`).
#[derive(Clone, Copy, Debug)]
pub struct FixedSnowRng(pub f64);

impl SnowRng for FixedSnowRng {
    #[inline]
    fn next_f64(&mut self) -> f64 {
        self.0
    }
}

#[inline]
pub fn sat(x: f64) -> f64 {
    x.clamp(0.0, 1.0)
}

#[inline]
pub fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
pub fn smooth(lo: f64, hi: f64, x: f64) -> f64 {
    let q = sat((x - lo) / (hi - lo));
    q * q * (3.0 - 2.0 * q)
}

#[inline]
pub fn edge(d: f64, r: f64) -> f64 {
    let q = (d / r).min(1.0);
    (q * (2.0 - q)).max(0.0).sqrt()
}

#[inline]
pub fn approach(dt: f64, tau: f64) -> f64 {
    1.0 - (-dt / tau).exp()
}

#[inline]
pub fn round_js(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// Exact 32-bit coordinate hash matching reference `n(e, t)`.
#[inline]
pub fn coord_hash(x: i32, y: i32) -> f64 {
    let mut e = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263));
    e = (e ^ ((e as u32) >> 13) as i32).wrapping_mul(0x4BF1_9F61);
    let u = (e ^ ((e as u32) >> 16) as i32) as u32;
    (u as f64) / 4_294_967_296.0
}

pub fn noise_1d(x: f64, seed: i32) -> f64 {
    let i = x.floor();
    let ii = i as i32;
    let a = coord_hash(ii, seed);
    let b = coord_hash(ii.wrapping_add(1), seed);
    (a + (b - a) * smooth(0.0, 1.0, x - i)) * 2.0 - 1.0
}

pub fn noise_2d(x: f64, y: f64, period: i32) -> f64 {
    let ax = x.floor() as i32;
    let ay = y.floor() as i32;
    let sx = smooth(0.0, 1.0, x - x.floor());
    let sy = smooth(0.0, 1.0, y - y.floor());
    let row = |ry: i32| {
        let m = |v: i32| v.rem_euclid(period);
        coord_hash(m(ax), m(ry)) * (1.0 - sx) + coord_hash(m(ax.wrapping_add(1)), m(ry)) * sx
    };
    let c0 = row(ay);
    let c1 = row(ay.wrapping_add(1));
    c0 + (c1 - c0) * sy
}

pub fn softmax_height(values: &[f64], k: f64) -> f64 {
    let sum: f64 = values.iter().map(|&v| (v / k).exp()).sum();
    k * sum.ln()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DebrisShape {
    pub shape: u8,
    pub size: f64,
}

pub fn make_debris_shape(n: f64, rng: &mut dyn SnowRng) -> Option<DebrisShape> {
    if n < 2.0 {
        return None;
    }
    let shape = (rng.next_f64() * 12.0).floor() as u8;
    let size = n.sqrt() * 1.55 * 2.0f64.powf(0.35 * (2.0 * rng.next_f64() - 1.0));
    Some(DebrisShape { shape, size })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec2 {
    pub x: f64,
    pub z: f64,
}

impl Vec2 {
    pub const fn new(x: f64, z: f64) -> Self {
        Self { x, z }
    }
}

/// Debris shape helper for flake spin / angular math.
#[inline]
pub fn wrap_angle(a: f64) -> f64 {
    a.rem_euclid(2.0 * PI)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SgrMousePhase {
    Down,
    Move,
    Drag,
    Up,
    WheelUp,
    WheelDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SgrMouseEvent {
    /// Low button id: `0` primary, `1` middle, `2` secondary, `3` none/motion.
    pub button: u8,
    pub phase: SgrMousePhase,
    pub col_0: usize,
    pub row_0: usize,
    pub mods: u8,
}

/// Streaming SGR mouse parser (`ESC [ < Cb ; Cx ; Cy M|m`) that preserves
/// non-mouse bytes verbatim for normal keyboard handling.
#[derive(Default)]
pub struct SgrMouseParser {
    buf: Vec<u8>,
    active: bool,
    pending_esc: bool,
}

impl SgrMouseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw stdin bytes. Returns `(mouse_events, passthrough_keyboard_bytes)`.
    pub fn feed(&mut self, bytes: &[u8]) -> (Vec<SgrMouseEvent>, Vec<u8>) {
        let mut events = Vec::new();
        let mut pass = Vec::new();
        for &b in bytes {
            if self.active {
                if b == b'M' || b == b'm' {
                    if let Some(ev) = parse_sgr_body(&self.buf, b == b'm') {
                        events.push(ev);
                    }
                    self.buf.clear();
                    self.active = false;
                } else if self.buf.len() < 32 && (b.is_ascii_digit() || b == b';') {
                    self.buf.push(b);
                } else {
                    pass.extend_from_slice(b"\x1b[<");
                    pass.extend_from_slice(&self.buf);
                    pass.push(b);
                    self.buf.clear();
                    self.active = false;
                }
                continue;
            }
            if self.pending_esc {
                self.pending_esc = false;
                if b == b'[' {
                    self.buf.clear();
                    self.buf.push(b'[');
                    continue;
                }
                pass.push(0x1B);
                pass.push(b);
                continue;
            }
            if !self.buf.is_empty() && self.buf[0] == b'[' {
                self.buf.clear();
                if b == b'<' {
                    self.active = true;
                    continue;
                }
                pass.push(0x1B);
                pass.push(b'[');
                pass.push(b);
                continue;
            }
            if b == 0x1B {
                self.pending_esc = true;
            } else {
                pass.push(b);
            }
        }
        (events, pass)
    }

    pub fn flush_pending(&mut self) -> Vec<u8> {
        let mut pass = Vec::new();
        if self.pending_esc {
            self.pending_esc = false;
            pass.push(0x1B);
        }
        if !self.buf.is_empty() && !self.active {
            pass.push(0x1B);
            pass.extend_from_slice(&self.buf);
            self.buf.clear();
        }
        pass
    }
}

fn parse_sgr_body(buf: &[u8], is_release: bool) -> Option<SgrMouseEvent> {
    let s = std::str::from_utf8(buf).ok()?;
    let mut it = s.split(';');
    let cb = it.next()?.parse::<u16>().ok()?;
    let cx = it.next()?.parse::<usize>().ok()?;
    let cy = it.next()?.parse::<usize>().ok()?;
    if it.next().is_some() {
        return None;
    }
    let mods = ((cb >> 2) & 0x07) as u8;
    let motion = (cb & 32) != 0;
    let wheel = (cb & 64) != 0;
    let low = (cb & 0x03) as u8;
    let extra = (cb & 128) != 0;
    let button = if extra { 4 + low } else { low };
    let phase = if wheel {
        if low == 0 {
            SgrMousePhase::WheelUp
        } else {
            SgrMousePhase::WheelDown
        }
    } else if is_release {
        SgrMousePhase::Up
    } else if motion {
        if button == 3 {
            SgrMousePhase::Move
        } else {
            SgrMousePhase::Drag
        }
    } else {
        SgrMousePhase::Down
    };
    Some(SgrMouseEvent {
        button,
        phase,
        col_0: cx.saturating_sub(1),
        row_0: cy.saturating_sub(1),
        mods,
    })
}
