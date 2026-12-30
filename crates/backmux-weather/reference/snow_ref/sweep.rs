//! Rate-independent tick-boundary pointer-sweep integration for `SnowRefEngine` (`RC2` §8, `V09`).
//!
//! Eliminates the 4 ms drag clamp and double `hand.step()` calls: pointer events never
//! step physics inline, zero-time samples update targets without adding elapsed time,
//! interior turnbacks and ownership transitions (`Down`/`Up`) split each tick's
//! `[start_ns, end_ns]` interval so total integrated time equals `dt` exactly once.
use super::math::RefVec2;
use super::SnowRefEngine;
use crate::pointer_queue::{TickPointerEvent, TickPointerSlice};
use fluitty_scene_api::{PointerPhase, PointerSample};

const TURNBACK_DEV_CELLS: f32 = 0.25;

/// Update pointer target, velocity estimate, pile dig sweep, and wake segment WITHOUT
/// stepping `hand.step()`. Zero elapsed time updates target without adding time.
pub(crate) fn apply_pointer_target(
    snow: &mut SnowRefEngine,
    col: f32,
    row: f32,
    timestamp_ms: u64,
    force_entry_reset: bool,
) -> bool {
    if !col.is_finite() || !row.is_finite() {
        return false;
    }
    let sx = (f64::from(col) + 0.5) * 8.0;
    let sy = (f64::from(row) + 0.5) * 16.0;
    let z = snow.ref_h - sy;
    let entry = force_entry_reset || !snow.wakes.has_anchor();
    let h = &mut snow.piles.hand;
    let raw_elapsed = (timestamp_ms as f64 - h.at_ms).max(0.0);

    if entry || raw_elapsed > 200.0 {
        h.vx = 0.0;
        h.vy = 0.0;
    } else if raw_elapsed > 0.0 {
        let k = 1.0 - (-raw_elapsed / 30.0).exp();
        h.vx += k * (((sx - h.x) * 1000.0 / raw_elapsed).clamp(-1500.0, 1500.0) - h.vx);
        h.vy += k * (((sy - h.y) * 1000.0 / raw_elapsed).clamp(-1500.0, 1500.0) - h.vy);
    }

    if !entry
        && raw_elapsed <= 200.0
        && (sx != h.x || sy != h.y)
        && snow.hand.balls.pushed.is_none()
        && snow.hand.balls.held.is_none()
    {
        let n = (((sx - h.x).abs()) / 8.0).ceil().max(1.0) as usize;
        for k in 0..n {
            let t = (k as f64 + 0.5) / n as f64;
            let cx = h.x + (sx - h.x) * t;
            let cut = snow.ref_h - (h.y + (sy - h.y) * t);
            snow.piles.on_box.dig(cx, cx, cut);
            if snow.exposure_s > 600.0 {
                snow.piles.ground.dig(cx, cx, cut);
            }
        }
    }

    h.x = sx;
    h.y = sy;
    h.at_ms = timestamp_ms as f64;
    snow.hand.point(
        RefVec2::new(sx, z),
        entry || raw_elapsed > 200.0,
        &mut snow.drift,
    );
    snow.wakes.record_segment(sx, sy, timestamp_ms);
    true
}

/// Direct non-stepping sample handler (for direct `SnowRefEngine` callers outside `EngineWorld`):
/// updates pointer intent/ownership (`Down`/`Up`) without invoking `hand.step()`.
pub(crate) fn apply_direct_pointer_sample(snow: &mut SnowRefEngine, sample: PointerSample) -> bool {
    if !apply_pointer_target(snow, sample.col, sample.row, sample.timestamp_ms, false) {
        return false;
    }
    if sample.is_secondary {
        match sample.phase {
            PointerPhase::Down => {
                if snow
                    .hand
                    .can_grab_surface(&snow.drift, &snow.piles.on_box, &snow.piles.ground)
                {
                    snow.hand.grab(&mut snow.drift, &mut snow.rng);
                    return true;
                }
            }
            PointerPhase::Up if snow.hand.balls.held.is_some() => {
                snow.hand.drop(&mut snow.drift, &mut snow.rng);
                return true;
            }
            PointerPhase::Drag | PointerPhase::Move | PointerPhase::Up => {}
        }
    }
    !snow.wakes.is_empty()
}

/// Collect ownership transitions (`Down`/`Up`) plus any interior turnback / high-deflection
/// waypoints so collinear 30/250/1,000 Hz sweeps integrate in one step while interior round-trips
/// (e.g. `x=2 -> x=80 -> x=2` within 16 ms) execute both legs with exact sub-tick `dt` closure.
fn collect_split_events(slice: &TickPointerSlice) -> Vec<TickPointerEvent> {
    let mut splits: Vec<TickPointerEvent> = Vec::with_capacity(slice.events.len() + 2);
    let n = slice.path.len();
    for (idx, &ev) in slice.path.iter().enumerate() {
        if matches!(ev.phase, PointerPhase::Down | PointerPhase::Up) {
            splits.push(ev);
            continue;
        }
        if idx == 0 || idx + 1 >= n {
            continue;
        }
        let prev = slice.path[idx - 1];
        let next = slice.path[idx + 1];
        if is_turnback_or_corner(prev, ev, next) {
            splits.push(ev);
        }
    }
    splits
}

fn is_turnback_or_corner(a: TickPointerEvent, b: TickPointerEvent, c: TickPointerEvent) -> bool {
    let abx = b.col - a.col;
    let aby = b.row - a.row;
    let bcx = c.col - b.col;
    let bcy = c.row - b.row;
    let ab_len = abx.hypot(aby);
    let bc_len = bcx.hypot(bcy);
    if ab_len < TURNBACK_DEV_CELLS || bc_len < TURNBACK_DEV_CELLS {
        return false;
    }
    // Direction reversal (dot < 0) or perpendicular deviation from chord (a -> c) > 0.25 cells.
    if abx * bcx + aby * bcy < 0.0 {
        return true;
    }
    let acx = c.col - a.col;
    let acy = c.row - a.row;
    let ac_len = acx.hypot(acy);
    if ac_len <= 1e-4 {
        return ab_len >= TURNBACK_DEV_CELLS;
    }
    let perp = (abx * acy - aby * acx).abs() / ac_len;
    perp > TURNBACK_DEV_CELLS
}

/// Integrate `snow.hand` across one tick `[slice.start_ns, slice.end_ns]` exactly once,
/// splitting at any mid-tick `Down`/`Up` ownership transitions or interior turnbacks so
/// sub-intervals sum to `dt`.
pub(crate) fn step_hand_with_sweep(snow: &mut SnowRefEngine, dt: f64, slice: &TickPointerSlice) {
    if slice.end_ns <= slice.start_ns {
        snow.hand.step(
            dt,
            snow.ref_h,
            &mut snow.drift,
            &mut snow.piles.on_box,
            &mut snow.rng,
        );
        snow.hand_integrated_s += dt;
        snow.hand_step_calls = snow.hand_step_calls.saturating_add(1);
        return;
    }

    let splits = collect_split_events(slice);
    let mut cursor_ns = slice.start_ns;
    for ev in &splits {
        let sub_ns = ev.time_ns.saturating_sub(cursor_ns);
        apply_pointer_target(snow, ev.col, ev.row, ev.time_ns / 1_000_000, ev.entry_reset);
        if sub_ns > 0 {
            let sub_dt = (sub_ns as f64) * 1e-9;
            snow.hand.step(
                sub_dt,
                snow.ref_h,
                &mut snow.drift,
                &mut snow.piles.on_box,
                &mut snow.rng,
            );
            snow.hand_integrated_s += sub_dt;
            snow.hand_step_calls = snow.hand_step_calls.saturating_add(1);
            cursor_ns = ev.time_ns;
        }
        if ev.is_secondary {
            match ev.phase {
                PointerPhase::Down => {
                    if snow.hand.can_grab_surface(
                        &snow.drift,
                        &snow.piles.on_box,
                        &snow.piles.ground,
                    ) {
                        snow.hand.grab(&mut snow.drift, &mut snow.rng);
                    }
                }
                PointerPhase::Up if snow.hand.balls.held.is_some() => {
                    snow.hand.drop(&mut snow.drift, &mut snow.rng);
                }
                _ => {}
            }
        }
    }

    if let Some((col, row, _, entry_reset)) = slice.end_point {
        apply_pointer_target(snow, col, row, slice.end_ns / 1_000_000, entry_reset);
    }

    let rem_ns = slice.end_ns.saturating_sub(cursor_ns);
    if rem_ns > 0 {
        let rem_dt = (rem_ns as f64) * 1e-9;
        snow.hand.step(
            rem_dt,
            snow.ref_h,
            &mut snow.drift,
            &mut snow.piles.on_box,
            &mut snow.rng,
        );
        snow.hand_integrated_s += rem_dt;
        snow.hand_step_calls = snow.hand_step_calls.saturating_add(1);
    }
}
