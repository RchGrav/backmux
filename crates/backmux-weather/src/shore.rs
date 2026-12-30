//! Shoreline inhabitants. The shared agent solver owns all motion and contacts.
use crate::policy::*;
use std::f32::consts::PI;

const HIGH: f32 = 1.0e5;

fn change(mask: u32, when: Vec<Gate>, next: u8) -> Rule {
    rule(mask, when, S::Constant, None, 1.0, O::Mode(next))
}

fn drive(mask: u32, input: S, gain: f32, effect: O) -> Rule {
    rule(mask, vec![], input, None, gain, effect)
}

fn bias(mask: u32, gain: f32, effect: O) -> Rule {
    drive(mask, S::Constant, gain, effect)
}

#[path = "octopus.rs"]
mod cephalopod;
pub(crate) use cephalopod::octopus;

fn below(s: S, end: f32) -> Gate {
    gate(s, -HIGH, end)
}
fn above(s: S, start: f32) -> Gate {
    gate(s, start, HIGH)
}

const LAND: u32 = 1;
const PADDLE: u32 = 2;
const DABBLE: u32 = 4;
const BOB: u32 = 8;
const FLY: u32 = 16;
const KICK: u32 = 32;
const SWIM: u32 = PADDLE | DABBLE | BOB | KICK;

pub(crate) fn mallard(p: &mut AgentPopulation) {
    p.traits = [0.88, 0.12, 0.65, 0.76, 0.78, 0.60, 1.0, 0.82];
    p.spread = [0.10, 0.08, 0.16, 0.13, 0.18, 0.14, 0.11, 0.12];
    p.position = [-7.4, 1.15, 8.4];
    p.velocity = [1.8, -0.44, -1.96];
    p.jitter = [1.22, 0.54, 0.6];
    p.contact_impulse = 0.96;
    p.spawn_gates = vec![
        gate(S::FluidDepth, 12.0, HIGH),
        gate(S::Wind, 0.0, 0.48),
        gate(S::Vorticity, -0.05, 0.05),
        gate(S::Crust, 0.0, 0.35),
    ];
    p.despawn_margin = Some(30.0);

    p.rules = vec![
        // Descend from depth. Flare the feet before splashing down, then
        // cut the propulsive stroke and coast on the current.
        drive(LAND, S::Depth, -3., O::Z),
        bias(LAND, 3.9, O::Z),
        drive(LAND, S::X, -3., O::X),
        bias(LAND, -2.85, O::X),
        bias(LAND, 3.4, O::Drag),
        limited(drive(LAND, S::Surface, -4., O::Y), -6., 2.),
        rule(
            LAND,
            vec![above(S::Depth, 2.15)],
            S::Constant,
            None,
            2.2,
            O::Y,
        ),
        bias(LAND, 0.67, O::Effort),
        change(
            LAND,
            vec![below(S::Depth, 1.72), below(S::Surface, 0.15)],
            1,
        ),
        rule(SWIM, vec![], S::Separation, Some(SOCIAL), 0.36, O::Force),
        limited(drive(SWIM, S::Current, 0.45, O::X), -0.38, 0.38),
        // A moving bird displaces the surface between crossings too.
        // Remain near the waterline during the paddling stroke before
        // pitching forward to feed.
        bias(SWIM, 3.1, O::Drag),
        limited(drive(SWIM, S::Surface, -27.0, O::Y), -3.8, 3.8),
        bias(PADDLE, -0.18, O::Y),
        // The feet press on the water while the body is still above it.
        // Their impulse follows paddling speed, independent of any dive.
        rule(
            PADDLE,
            vec![gate(S::Surface, 0.005, 0.055)],
            S::Vx,
            Some(ENERGY),
            4.1,
            O::Impulse,
        ),
        drive(PADDLE, S::Vy, -6., O::Y),
        bias(PADDLE, -0.54, O::Effort),
        rule(PADDLE | KICK, vec![], S::Constant, Some(ENERGY), 2.86, O::X),
        change(
            PADDLE,
            vec![above(S::ModeTime, 0.54), below(S::Surface, 0.015)],
            5,
        ),
        bias(KICK, 1.15, O::Y),
        bias(KICK, 0.41, O::Effort),
        bias(KICK, 0.12, O::Bank),
        change(KICK, vec![above(S::Surface, 0.042)], 1),
        // A hungry bird dives after building up speed. Breath ends the
        // dabble. On resurfacing it overshoots and shakes its bill.
        rule(
            KICK,
            vec![above(S::Vx, 0.53), above(S::Surface, 0.02)],
            S::Constant,
            Some(CURIOSITY),
            0.9,
            O::Mode(2),
        ),
        bias(DABBLE, -1.95, O::Y),
        bias(DABBLE, -1.05, O::Bank),
        bias(DABBLE, 0.54, O::Effort),
        bias(DABBLE, 0.26, O::Impulse),
        change(DABBLE, vec![above(S::Breath, 0.36)], 3),
        bias(BOB, 3.1, O::Y),
        bias(BOB, 0.22, O::Bank),
        bias(BOB, 0.79, O::Effort),
        change(BOB, vec![above(S::Surface, 0.07)], 1),
        // Even during a dabble, rising ice, a fast pointer or loss of
        // water sends the flock airborne. Keep going past the margin.
        change(SWIM, vec![above(S::Crust, 0.29)], 4),
        change(SWIM, vec![below(S::Stamina, 0.65)], 4),
        change(LAND | SWIM, vec![below(S::FluidDepth, 7.9)], 4),
        change(LAND | SWIM, vec![above(S::Vorticity, 0.32)], 4),
        change(LAND | SWIM, vec![below(S::Vorticity, -0.32)], 4),
        change(LAND | SWIM, vec![above(S::Flash, 0.6)], 4),
        change(
            LAND | SWIM,
            vec![gate(S::Pointer, 0.001, 0.68), above(S::PointerSpeed, 1.)],
            4,
        ),
        rule(0, vec![], S::Obstacle, Some(CAUTION), 1.7, O::Force),
        bias(FLY, 1.4, O::Drag),
        rule(FLY, vec![], S::Constant, Some(ENERGY), 3.1, O::Y),
        bias(FLY, 3.5, O::X),
        bias(FLY, 0.32, O::Bank),
        bias(FLY, 1.22, O::Effort),
    ];
    let axis = [0., 0., 1.];
    for (leg, foot, phase) in [("near-leg", "near-foot", 0.), ("far-leg", "far-foot", PI)] {
        oscillate(p, leg, axis, 0.41, 1.94, phase);
        oscillate(p, foot, axis, 0.48, 1.94, phase - 0.74);
        p.rules.push(bias(FLY, -0.64, O::Joint(joint(p, leg))));
        p.rules.push(bias(LAND, 0.51, O::Joint(joint(p, foot))));
    }
    for (part, swing, phase) in [
        ("near-secondary", 0.28, 0.0),
        ("far-secondary", -0.28, 0.0),
        ("near-primary", 0.21, -0.62),
        ("far-primary", -0.21, -0.62),
    ] {
        oscillate(p, part, [0.47, 0., 0.88], swing, 1.7, phase);
        p.rules
            .push(bias(FLY, -2.4 * swing.abs(), O::Joint(joint(p, part))));
    }
    oscillate(p, "tail", axis, 0.19, 2.1, PI);
    oscillate(p, "neck", axis, 0.09, 1.2, 0.);
    oscillate(p, "head", axis, 0.14, 1.2, -1.0);
    oscillate(p, "bill", axis, 0.08, 3.8, 0.);
    for (part, angle) in [("neck", -0.64), ("head", -0.39), ("tail", -0.36)] {
        p.rules.push(bias(DABBLE, angle, O::Joint(joint(p, part))));
    }
    p.rules.push(bias(BOB, 0.36, O::Joint(joint(p, "head"))));
}
