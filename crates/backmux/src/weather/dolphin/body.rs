//! Miniature dolphin for a dot-addressed terminal compositor.
//! Coordinates and distances are in world dots, +x right, +y down.
//! Only the final compositor knows about terminal cells, colors and glyphs.
//!
//! Advance phase in cycles, e.g. phase += cycles_per_second * dt.
//! Freeze it at 0.25 for a long glide. Heading is the tangent at the chest.
//! During a turn use bend = 7.0 * angular_velocity / swim_speed, with
//! swim_speed in dots/s. A positive turn curves the trailing tail down
//! in local coordinates. Keep the same side throughout a vertical loop.
//!
//! Pass the coverage to the existing dot buffer.
//! Dolphin { x: 40.25, y: 26.0, heading: 0.0, phase: 0.25,
//!           bend: 0.0, mirrored: false }.paint(|x, y, coverage| {
//!     // Composite coverage into the world-space effects buffer.
//! });

pub type Pose = [u16; 8];

/// Bit 12 is the left edge. A set bit covers one dot.
/// All poses share the same chest pivot at (7, 4) measured at dot centers.
/// The tail changes pitch on the return stroke instead of playing in reverse.
pub const DOLPHIN: [Pose; 8] = [
    // 0  Bottom of stroke. The flukes are angled back.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0000111110100,
        0b0001111111111,
        0b0011001110000,
        0b1110011000000,
        0b0001000000000,
    ],
    // 1  Lift begins at the tail stock. The flukes trail below.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0000111110100,
        0b0011111111111,
        0b1110001110000,
        0b0010011000000,
        0b0000000000000,
    ],
    // 2  Mid-upstroke. Body extends.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0001111110100,
        0b1111111111111,
        0b0100001110000,
        0b0010011000000,
        0b0000000000000,
    ],
    // 3  Flukes rise and begin to pitch over.
    [
        0b0000011000000,
        0b0000001100000,
        0b1000011111000,
        0b0111111110100,
        0b1001111111111,
        0b0000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 4  Top reversal. The tail arches above the spine.
    [
        0b0000011000000,
        0b1000001100000,
        0b0111111111000,
        0b1100111110100,
        0b0000111111111,
        0b0000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 5  Downstroke begins with the blades still high.
    [
        0b0000011000000,
        0b0000001100000,
        0b1100011111000,
        0b0111111110100,
        0b1000111111111,
        0b0000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 6  Mid-downstroke. The tail stock leads the blades.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b1101111110100,
        0b0111111111111,
        0b1000001110000,
        0b0000011000000,
        0b0000000000000,
    ],
    // 7  The tail sweeps down and opens for the next lift.
    [
        0b0000011000000,
        0b0000001100000,
        0b0000011111000,
        0b0000111110100,
        0b1111111111111,
        0b0110001110000,
        0b1000011000000,
        0b0000000000000,
    ],
];

#[derive(Clone, Copy, Debug, Default)]
pub struct Dolphin {
    pub x: f32,
    pub y: f32,
    /// Clockwise radians. 0 right, PI/2 down, PI left, -PI/2 up.
    pub heading: f32,
    /// Cycles. Fractional and negative phases wrap continuously.
    pub phase: f32,
    /// Tail tangent lag in radians over seven dots. Use about ±0.9 in a tight loop.
    pub bend: f32,
    /// Show the opposite flank. Set true for an upright leftward cruise.
    pub mirrored: bool,
}

impl Dolphin {
    /// Emit each covered world dot once. Coverage is 1..=255.
    /// The caller owns screen clipping, coloring, compositing and Braille packing.
    pub fn paint(&self, mut dot: impl FnMut(i32, i32, u8)) {
        let t = self.phase.rem_euclid(1.0) * 8.0;
        let i = t.floor() as usize % 8;
        let (a, b) = (&DOLPHIN[i], &DOLPHIN[(i + 1) % 8]);
        let mix = t.fract();
        let (sin, cos) = self.heading.sin_cos();
        let k = self.bend / 7.0;
        let sign = if self.mirrored { -1.0 } else { 1.0 };
        let cx = self.x.round() as i32;
        let cy = self.y.round() as i32;

        // Distance to the pivot is bounded by centerline length + body half-width.
        let radius = if k == 0.0 { 10 } else { 13 };

        // Inverse sampling keeps the body solid at diagonal headings.
        // The 4 × 4 samples represent area, with no temporal dithering.
        for y in cy - radius..=cy + radius {
            for x in cx - radius..=cx + radius {
                let mut count = [0u32; 2];
                for dy in [-0.375, -0.125, 0.125, 0.375] {
                    for dx in [-0.375, -0.125, 0.125, 0.375] {
                        let u = (x as f32 - self.x) + dx;
                        let v = (y as f32 - self.y) + dy;
                        let mut along = u * cos + v * sin;
                        let mut across = v * cos - u * sin;

                        // The head leads. Unwrap the curved spine behind it.
                        if along < 0.0 && k != 0.0 {
                            let p = along * k;
                            let q = 1.0 - across * k;
                            along = p.atan2(q) / k;
                            across = (2.0 * across - k * (u * u + v * v))
                                   / (1.0 + (p * p + q * q).sqrt());
                        }
                        let sx = (along + 7.5).floor() as i32;
                        let sy = (across * sign + 4.5).floor() as i32;
                        if (0..13).contains(&sx) && (0..8).contains(&sy) {
                            let bit = 12 - sx;
                            count[0] += ((a[sy as usize] >> bit) & 1) as u32;
                            count[1] += ((b[sy as usize] >> bit) & 1) as u32;
                        }
                    }
                }
                let area = count[0] as f32 * (1.0 - mix) + count[1] as f32 * mix;
                let coverage = (area * (255.0 / 16.0)).round() as u8;
                if coverage != 0 { dot(x, y, coverage); }
            }
        }
    }
}

