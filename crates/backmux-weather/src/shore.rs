//! Shoreline inhabitants. The shared agent solver owns all motion and contacts.
use crate::policy::*;
use std::f32::consts::{FRAC_PI_2, PI};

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

const WATCH: u32 = 1;
const JET: u32 = 1 << 1;
const COAST: u32 = 1 << 2;
const REACH: u32 = 1 << 3;
const ESCAPE: u32 = 1 << 4;
const TURN: u32 = 1 << 5;
const HUNT: u32 = WATCH | JET | COAST | REACH;

pub(crate) fn octopus(p: &mut AgentPopulation) {
    p.traits = [0.67, 0.87, 0.12, 0.82, 0.87, 0.52, 1.05, 0.88];
    p.spread = [0.20, 0.10, 0.08, 0.12, 0.08, 0.20, 0.13, 0.11];
    p.position = [0.85, -2.95, 4.0];
    p.jitter = [2.1, 0.12, 0.15];
    p.velocity = [0.1, 0.0, 0.0];
    p.spawn_gates = vec![
        gate(S::FluidDepth, 36.0, HIGH),
        gate(S::Vorticity, -0.05, 0.05),
    ];
    p.target_population = Some(FISH);
    p.contact_impulse = 0.12;
    p.despawn_margin = Some(26.0);

    // Accelerate with a pulse, coast until slow, then pulse again. Close
    // to a fish coast through a half turn, reaching arms first. Different
    // entry and exit radii keep a hovering fish from flipping the pose.
    p.rules = vec![
        change(WATCH, vec![gate(S::Target, 0.01, HIGH)], 1),
        change(JET, vec![gate(S::Velocity, 1.18, HIGH)], 2),
        change(COAST, vec![gate(S::Velocity, 0.0, 0.38)], 1),
        change(JET | COAST, vec![gate(S::Target, 0.001, 0.55)], 5),
        change(TURN, vec![gate(S::Velocity, 0.0, 0.24)], 3),
        change(TURN | REACH, vec![gate(S::Target, 0.83, HIGH)], 1),
        change(HUNT | TURN, vec![gate(S::Target, 0.0, 0.0009)], 0),
        change(ESCAPE, vec![gate(S::Velocity, 0.85, HIGH)], 2),
        change(0, vec![gate(S::Flash, 0.4, HIGH)], 4),
        change(0, vec![gate(S::Vorticity, 0.35, HIGH)], 4),
        change(0, vec![gate(S::Vorticity, -HIGH, -0.35)], 4),
        change(0, vec![gate(S::FluidDepth, 0.0, 12.0)], 4),
        change(
            0,
            vec![
                gate(S::Pointer, 0.001, 0.84),
                gate(S::PointerSpeed, 0.1, HIGH),
            ],
            4,
        ),
        bias(WATCH | TURN | REACH, 3.6, O::Drag),
        bias(JET | COAST, 1.1, O::Drag),
        bias(ESCAPE, 1.5, O::Drag),
        rule(JET, vec![], S::Target, Some(AGGRESSION), 4.5, O::Force),
        rule(REACH, vec![], S::Target, Some(CURIOSITY), 1.6, O::Force),
        rule(HUNT, vec![], S::Obstacle, Some(CAUTION), 3.1, O::Force),
        // Hold the mantle below the surface while allowing vertical pursuit.
        limited(drive(HUNT, S::Surface, -4.0, O::Y), -3.0, 3.0),
        bias(HUNT, -1.9, O::Y),
        rule(
            HUNT,
            vec![gate(S::Ledge, 0.0, 0.23)],
            S::Constant,
            None,
            1.8,
            O::Y,
        ),
        bias(WATCH, -0.46, O::Effort),
        bias(JET, 0.69, O::Effort),
        bias(COAST, -0.56, O::Effort),
        bias(REACH, 0.33, O::Effort),
        bias(ESCAPE, 1.40, O::Effort),
        bias(ESCAPE, 0.82, O::Impulse),
        bias(JET, 0.38, O::Impulse),
        drive(ESCAPE, S::Edge, 2.2, O::Force),
        rule(
            ESCAPE,
            vec![gate(S::Pointer, 0.001, 1.0)],
            S::Pointer,
            Some(CAUTION),
            -5.0,
            O::Force,
        ),
        // The drawing's mantle points up. Rotate it into the direction of
        // travel. On the final approach put the arms on the leading side.
        limited(
            drive(JET | COAST | ESCAPE, S::Vx, -8.0, O::Bank),
            -FRAC_PI_2,
            FRAC_PI_2,
        ),
        // During the unpowered turn, falling speed gradually takes out
        // the counter-rotation. The arm side leads as the animal stops.
        limited(drive(TURN, S::Vx, -2.65, O::Bank), -PI, PI),
        limited(
            drive(TURN | REACH, S::Vx, 8.0, O::Bank),
            -FRAC_PI_2,
            FRAC_PI_2,
        ),
    ];
    arms(p);
}

fn arms(p: &mut AgentPopulation) {
    // Root and tip frequencies differ slightly. The tips trail the reach
    // and curl back, with the rear pair beating ahead of the weight-bearing pair.
    let arms = [
        ("arm-one", "arm-one-tip", -1.0, 0.42, 0.67, 0.0),
        ("arm-two", "arm-two-tip", 1.0, 0.38, 0.72, 2.8),
        ("arm-three", "arm-three-tip", -1.0, 0.28, 0.81, 1.4),
        ("arm-four", "arm-four-tip", 1.0, 0.31, 0.77, 4.1),
        ("arm-five", "arm-five-tip", -1.0, 0.24, 0.90, 2.1),
        ("arm-six", "arm-six-tip", 1.0, 0.26, 0.87, 5.3),
        ("arm-seven", "arm-seven-tip", -1.0, 0.20, 0.94, 3.6),
        ("arm-eight", "arm-eight-tip", 1.0, 0.18, 0.99, 0.7),
    ];
    for (arm, tip, side, sweep, hz, lead) in arms {
        oscillate(p, arm, [0., 0., side], sweep, hz, lead);
        oscillate(p, tip, [0., 0., side], sweep * 1.65, hz * 1.09, lead - 1.2);
        let root = O::Joint(joint(p, arm));
        let end = O::Joint(joint(p, tip));
        // Fold alongside the jet, spread on approach, then hook the tips.
        p.rules.push(bias(JET | ESCAPE, -sweep * 2.0, root));
        p.rules.push(bias(REACH, sweep, root));
        p.rules.push(bias(REACH, -0.69, end));
    }
}

const PADDLE: u32 = 1;
const DABBLE: u32 = 1 << 1;
const BOB: u32 = 1 << 2;
const FLY: u32 = 1 << 3;
const SWIM: u32 = PADDLE | DABBLE | BOB;

pub(crate) fn mallard(p: &mut AgentPopulation) {
    p.traits = [0.88, 0.12, 0.65, 0.76, 0.78, 0.60, 1.0, 0.82];
    p.spread = [0.10, 0.08, 0.16, 0.13, 0.18, 0.14, 0.11, 0.12];
    p.position = [-2.55, -1.65, 3.0];
    p.velocity = [0.33, 0.0, 0.0];
    p.jitter = [1.23, 0.12, 0.19];
    p.contact_impulse = 0.17;
    p.spawn_gates = vec![
        gate(S::FluidDepth, 12.0, HIGH),
        gate(S::Wind, 0.0, 0.48),
        gate(S::Vorticity, -0.05, 0.05),
        gate(S::Crust, 0.0, 0.35),
    ];
    p.despawn_margin = Some(30.0);

    // A little run-up, then a dabble with feet in the air. Breath ends
    // the dive. A brief upward overshoot gives a bill shake on resurfacing.
    p.rules = vec![
        change(
            PADDLE,
            vec![gate(S::Surface, -0.02, 0.05), gate(S::Vx, 0.48, HIGH)],
            1,
        ),
        change(DABBLE, vec![gate(S::Breath, 0.32, HIGH)], 2),
        change(BOB, vec![gate(S::Surface, 0.07, HIGH)], 0),
        // A disappearing pool triggers takeoff even halfway through a dive.
        change(SWIM, vec![gate(S::FluidDepth, 0.0, 7.9)], 3),
        change(SWIM, vec![gate(S::Vorticity, 0.32, HIGH)], 3),
        change(SWIM, vec![gate(S::Vorticity, -HIGH, -0.32)], 3),
        change(SWIM, vec![gate(S::Flash, 0.6, HIGH)], 3),
        bias(SWIM, 3.1, O::Drag),
        limited(drive(SWIM, S::Surface, -27.0, O::Y), -3.8, 3.8),
        bias(PADDLE, 0.41, O::Y),
        rule(PADDLE, vec![], S::Constant, Some(ENERGY), 2.9, O::X),
        bias(PADDLE, -0.55, O::Effort),
        bias(DABBLE, -1.95, O::Y),
        bias(DABBLE, -0.80, O::Bank),
        bias(DABBLE, 0.54, O::Effort),
        bias(DABBLE, 0.16, O::Impulse),
        bias(BOB, 3.1, O::Y),
        bias(BOB, 0.18, O::Bank),
        bias(BOB, 0.79, O::Effort),
        drive(0, S::Obstacle, 1.05, O::Force),
        bias(FLY, 1.4, O::Drag),
        bias(FLY, 4.2, O::Y),
        bias(FLY, 3.5, O::X),
        bias(FLY, 0.32, O::Bank),
        bias(FLY, 1.86, O::Effort),
    ];
    let axis = [0., 0., 1.];
    for (leg, foot, phase) in [("near-leg", "near-foot", 0.), ("far-leg", "far-foot", PI)] {
        oscillate(p, leg, axis, 0.41, 1.94, phase);
        oscillate(p, foot, axis, 0.48, 1.94, phase - 0.74);
        p.rules.push(bias(FLY, -0.64, O::Joint(joint(p, leg))));
    }
    for (part, swing, phase) in [
        ("near-secondary", 0.28, 0.0),
        ("far-secondary", -0.28, 0.0),
        ("near-primary", 0.21, -0.62),
        ("far-primary", -0.21, -0.62),
    ] {
        oscillate(p, part, [1., 0., 0.], swing, 1.7, phase);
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
