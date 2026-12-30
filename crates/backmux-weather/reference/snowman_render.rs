//! Subpixel rasterization, builder, and shatter helpers for `SnowBallSystem`.
//! Uses negative-space coal-eye cutouts (`alpha == 0`) and vivid chroma-distinct
//! carrot nose, terracotta neck scarf + side tail, and bark twig arms (`BM-123`).
use crate::physics::{MaterialBucket, MaterialLedger};
use crate::plan_exec::SubpixelSample;
use crate::snowman::SnowBall;
use crate::storage::{ParticlePool, ParticleSpawn};
use crate::weather_sim::MATERIAL_SNOW;
use std::f32::consts::PI;

/// Build a 3-tier settled snowman `(base, mid, head)` and return `(tiers, total_mass_quanta)`.
pub(crate) fn build_snowman_tiers(
    col_frac: f32,
    cols: u16,
    b_id: u32,
    m_id: u32,
    h_id: u32,
) -> ([SnowBall; 3], u64) {
    let x = f32::from(cols.max(8)) * col_frac.clamp(0.12, 0.88);
    let [base_m, mid_m, head_m] = backmux_weather::recipes::SNOW_V1.compact_tier_mass;
    let base = SnowBall {
        id: b_id,
        x_col: x,
        y_row: (1.4 + base_m.sqrt() * 0.36) * 0.25,
        vx: 0.0,
        vy: 0.0,
        mass: base_m,
        angle: 0.0,
        stacked_on: None,
        head_dwell_s: 0.0,
        has_scarf: false,
        grounded: true,
        held: false,
        dormant: false,
    };
    let mid_r = (1.4 + mid_m.sqrt() * 0.36) * 0.25;
    let mid = SnowBall {
        id: m_id,
        x_col: x,
        y_row: base.y_row + base.radius_rows() + mid_r * 0.88,
        vx: 0.0,
        vy: 0.0,
        mass: mid_m,
        angle: 0.0,
        stacked_on: Some(b_id),
        head_dwell_s: 0.0,
        has_scarf: false,
        grounded: true,
        held: false,
        dormant: false,
    };
    let head_r = (1.4 + head_m.sqrt() * 0.36) * 0.25;
    let head = SnowBall {
        id: h_id,
        x_col: x,
        y_row: mid.y_row + mid.radius_rows() + head_r * 0.88,
        vx: 0.0,
        vy: 0.0,
        mass: head_m,
        angle: 0.0,
        stacked_on: Some(m_id),
        head_dwell_s: 0.25,
        has_scarf: true,
        grounded: true,
        held: false,
        dormant: false,
    };
    let quanta = (base_m + mid_m + head_m).round() as u64;
    ([base, mid, head], quanta)
}

/// Shatter toppled snowballs back into airborne snow crumbs conserving `MaterialLedger` (`C05`).
pub(crate) fn shatter_toppled_balls(
    balls: &mut Vec<SnowBall>,
    to_shatter: &[u32],
    pool: &mut ParticlePool,
    ledger: &mut MaterialLedger,
) {
    if to_shatter.is_empty() {
        return;
    }
    let mut crumbs = Vec::new();
    balls.retain(|b| {
        if to_shatter.contains(&b.id) || b.stacked_on.is_some_and(|pid| to_shatter.contains(&pid)) {
            let q = (b.mass.round() as usize)
                .min(pool.available_capacity())
                .min(64);
            for k in 0..q {
                let a = (k as f32) * 0.7;
                crumbs.push(ParticleSpawn {
                    x: b.x_col + a.cos() * 1.2,
                    y: b.y_row + a.sin().abs() * 1.5,
                    z: 0.0,
                    vx: a.cos() * 4.5,
                    vy: 1.5 + a.sin().abs() * 3.0,
                    vz: 0.0,
                    mass: 1.0,
                    material: MATERIAL_SNOW,
                    rgb: [232, 244, 255],
                    support_row: None,
                });
            }
            let moved = (q as u64).min(ledger.held_in_entities);
            if moved > 0 {
                ledger.transfer(
                    MaterialBucket::HeldInEntities,
                    MaterialBucket::Airborne,
                    moved,
                );
            }
            false
        } else {
            true
        }
    });
    if !crumbs.is_empty() {
        let _ = pool.spawn_batch(&crumbs);
    }
}

/// Rasterize snowballs and assembled snowmen bounded strictly within `ground_rows`
/// (above protected bars), using negative-space eye cutouts and vivid scarf/nose/arm colors.
pub(crate) fn collect_snowman_samples(
    balls: &[SnowBall],
    cols: u16,
    ground_rows: u16,
    y_min_px: i32,
    out: &mut Vec<SubpixelSample>,
) {
    let w_px = i32::from(cols.max(1)) * 2;
    let h_px = i32::from(ground_rows.max(1)) * 4;
    for b in balls {
        let r = b.radius_px();
        let cx = (b.x_col * 2.0).round() as i32;
        let cy = ((h_px as f32 - 1.0) - b.y_row * 4.0).round() as i32;
        let ri = r.ceil() as i32;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                if (dx * dx + dy * dy) as f32 <= r * r {
                    let shade = (228.0 + (-(dx as f32) * 0.3 - (dy as f32) * 0.4) * 5.0)
                        .clamp(178.0, 250.0) as u8;
                    push_px(
                        out,
                        w_px,
                        h_px,
                        y_min_px,
                        cx + dx,
                        cy + dy,
                        [shade, shade, shade.saturating_add(4)],
                        255,
                    );
                }
            }
        }
        let has_child = balls.iter().any(|c| c.stacked_on == Some(b.id));
        let is_head = b.stacked_on.is_some() && !has_child && b.head_dwell_s >= 0.15;
        if is_head {
            let ex = (r * 0.38).round().max(1.0) as i32;
            let ey = cy - (r * 0.28).round().max(1.0) as i32;
            // Carve negative-space coal-eye holes (`alpha == 0`) so eyes read crisply on 2x4 Braille.
            push_px(out, w_px, h_px, y_min_px, cx - ex, ey, [0, 0, 0], 0);
            push_px(out, w_px, h_px, y_min_px, cx + ex, ey, [0, 0, 0], 0);
            // Protruding vivid orange carrot nose (`chroma >= 75`).
            for step in 0..=2 {
                push_px(
                    out,
                    w_px,
                    h_px,
                    y_min_px,
                    cx + step,
                    cy,
                    [255, 132, 36],
                    255,
                );
            }
            if b.has_scarf {
                // 2-subpixel crimson-terracotta neck scarf + hanging side tail outside torso rim.
                let sy = cy + ri.max(1);
                for sx in -(ri + 1)..=(ri + 1) {
                    push_px(out, w_px, h_px, y_min_px, cx + sx, sy, [232, 74, 52], 255);
                    push_px(
                        out,
                        w_px,
                        h_px,
                        y_min_px,
                        cx + sx,
                        sy + 1,
                        [220, 66, 46],
                        255,
                    );
                }
                let tx = cx + ri + 1;
                for dy in 1..=3 {
                    push_px(out, w_px, h_px, y_min_px, tx, sy + dy, [212, 58, 40], 255);
                    push_px(
                        out,
                        w_px,
                        h_px,
                        y_min_px,
                        tx + 1,
                        sy + dy,
                        [198, 52, 36],
                        255,
                    );
                }
            }
            if let Some(parent) = b
                .stacked_on
                .and_then(|pid| balls.iter().find(|p| p.id == pid))
            {
                let pcx = (parent.x_col * 2.0).round() as i32;
                let pcy = ((h_px as f32 - 1.0) - parent.y_row * 4.0).round() as i32;
                let pr = parent.radius_px().round() as i32;
                let wave = ((b.head_dwell_s / 1.6).min(1.0) * PI).sin();
                let arm_dy = (wave * 2.0).round() as i32;
                for s in 1..=4 {
                    push_px(
                        out,
                        w_px,
                        h_px,
                        y_min_px,
                        pcx - pr - s,
                        pcy - s / 2,
                        [186, 128, 72],
                        255,
                    );
                    push_px(
                        out,
                        w_px,
                        h_px,
                        y_min_px,
                        pcx + pr + s,
                        pcy - arm_dy,
                        [186, 128, 72],
                        255,
                    );
                }
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn push_px(
    out: &mut Vec<SubpixelSample>,
    w: i32,
    h: i32,
    y_min: i32,
    x: i32,
    y: i32,
    rgb: [u8; 3],
    alpha: u8,
) {
    if x >= 0 && y >= y_min && x < w && y < h {
        out.push(SubpixelSample {
            x_px: x as u32,
            y_px: y as u32,
            rgb,
            alpha,
        });
    }
}
