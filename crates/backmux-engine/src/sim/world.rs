//! Deterministic RNG, surface queries, continuous world state, and authoring context.
use super::clock::MultiClockScheduler;
use super::env::{EnvBus, EnvState};

/// Fast deterministic SplitMix64 PRNG for reproducible effects and tests.
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }

    pub fn next_f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) / ((1u64 << 24) as f32)
    }

    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

/// Optional height-surface query interface for settling particles (e.g. snowbank).
pub trait SurfaceQuery {
    fn floor_y_at(&self, x: f32) -> f32;
}

/// Continuous world rectangle in virtual pixels (zero Braille/cell awareness).
#[derive(Clone, Debug)]
pub struct SimWorld {
    pub width_px: f32,
    pub height_px: f32,
    pub max_active_objects: usize,
    pub scheduler: MultiClockScheduler,
    pub env: EnvBus,
    pub rng: Rng,
    pub active_objects: usize,
    pub dormant_objects: usize,
}

impl SimWorld {
    pub fn new(width_px: usize, height_px: usize, seed: u64) -> Self {
        Self {
            width_px: width_px.max(1) as f32,
            height_px: height_px.max(1) as f32,
            max_active_objects: 2048,
            scheduler: MultiClockScheduler::new(),
            env: EnvBus::new(EnvState::default()),
            rng: Rng::new(seed),
            active_objects: 0,
            dormant_objects: 0,
        }
    }
}

/// Explicit authoring context exposed to programmable effects.
pub struct EffectAuthoringContext<'a> {
    pub now_ms: u64,
    pub dt_s: f32,
    pub world: &'a mut SimWorld,
    pub pointer_px: Option<(f32, f32)>,
    pub last_key: Option<char>,
    pub reported_damage: Vec<(usize, usize, usize, usize)>,
}

impl<'a> EffectAuthoringContext<'a> {
    pub fn report_damage(&mut self, x: usize, y: usize, w: usize, h: usize) {
        if w > 0 && h > 0 {
            self.reported_damage.push((x, y, w, h));
        }
    }

    pub fn env(&self) -> EnvState {
        self.world.env.state()
    }

    pub fn rng_f32(&mut self, lo: f32, hi: f32) -> f32 {
        self.world.rng.range_f32(lo, hi)
    }
}
