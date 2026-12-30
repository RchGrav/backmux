//! Core continuous `f64` numerical helpers and deterministic RNG for `snow_ref` (§2.1).
use std::f64::consts::PI;

pub trait SnowRng {
    /// Uniform sample in `[0, 1)`.
    fn next_f64(&mut self) -> f64;
}

/// Fast deterministic SplitMix64 PRNG for live scenes.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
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

/// Constant RNG matching `Backmux-Snow-Physics-and-Interactions.md` §13 & Appendix B (`0.5`).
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
    let mut e = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263));
    e = (e ^ ((e as u32) >> 13) as i32).wrapping_mul(0x4BF1_9F61);
    let u = (e ^ ((e as u32) >> 16) as i32) as u32;
    (u as f64) / 4_294_967_296.0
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
pub struct RefVec2 {
    pub x: f64,
    pub z: f64,
}

impl RefVec2 {
    pub const fn new(x: f64, z: f64) -> Self {
        Self { x, z }
    }
}

#[inline]
pub fn wrap_angle(a: f64) -> f64 {
    a.rem_euclid(2.0 * PI)
}
