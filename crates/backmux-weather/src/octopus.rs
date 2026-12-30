//! A hunt is a series of decisions on the previous pose. The terminal
//! velocity of a jet, coast length and recovery all depend on the animal.
use super::*;
use std::f32::consts::FRAC_PI_2;

// Each half-turn lasts sixteen 16ms steps. Both the successful strike
// and the retreat finish the revolution before the next approach.
const HALF_TURN: f32 = 0.256;
const ARRIVE: u32 = 1;
const WATCH: u32 = 1 << 1;
const STALK: u32 = 1 << 2;
const JET: u32 = 1 << 3;
const COAST: u32 = 1 << 4;
const BRAKE: u32 = 1 << 5;
const REACH: u32 = 1 << 6;
const GRIP: u32 = 1 << 7;
const MISS: u32 = 1 << 8;
const ESCAPE: u32 = 1 << 9;
const LEAVE: u32 = 1 << 10;
const SEARCH: u32 = WATCH | STALK;
const ATTACK: u32 = JET | COAST | BRAKE | REACH;
const HUNT: u32 = SEARCH | ATTACK | MISS | GRIP;

pub(crate) fn octopus(p: &mut AgentPopulation) {
    p.traits = [0.67, 0.87, 0.12, 0.82, 0.87, 0.52, 1.05, 0.88];
    p.spread = [0.20, 0.10, 0.08, 0.12, 0.08, 0.20, 0.13, 0.11];
    // Approach from depth. At admission the silhouette is just two dots.
    p.position = [-9.2, -9.1, 12.8];
    p.jitter = [1.5, 0.15, 0.6];
    p.velocity = [1.5, 1., -2.];
    p.spawn_gates = vec![above(S::FluidDepth, 36.), gate(S::Vorticity, -0.05, 0.05)];
    p.target_population = Some(FISH);
    // Outer tip reach of the 0.51-unit rig, allowing for its curled ends.
    p.capture_radius = 0.195;
    p.contact_impulse = 0.12;
    p.despawn_margin = Some(26.);

    p.rules = vec![
        // Damped approach. Find a depth below the actual surface before
        // settling down to watch. Keep the mantle clear of the bottom.
        bias(ARRIVE, 3.6, O::Drag),
        drive(ARRIVE, S::Depth, -3., O::Z),
        bias(ARRIVE, 4.35, O::Z),
        drive(ARRIVE, S::X, -3., O::X),
        bias(ARRIVE, -3., O::X),
        drive(ARRIVE, S::Surface, -12., O::Y),
        bias(ARRIVE, -4.2, O::Y),
        change(ARRIVE, vec![below(S::Depth, 1.84)], 1),
        bias(WATCH, 4.1, O::Drag),
        bias(WATCH, -0.53, O::Effort),
        change(
            WATCH,
            vec![above(S::Target, 0.001), below(S::Velocity, 0.115)],
            2,
        ),
        rule(STALK, vec![], S::Target, Some(CURIOSITY), 1.85, O::Force),
        bias(STALK, 2.4, O::Drag),
        bias(STALK, -0.29, O::Effort),
        change(
            STALK,
            vec![gate(S::Target, 0.001, 1.24), above(S::Stamina, 0.62)],
            3,
        ),
        change(STALK | JET | COAST, vec![below(S::Target, 0.0001)], 1),
        // Draw in the arms, jet mantle-first, cut thrust and glide.
        rule(JET, vec![], S::Target, Some(AGGRESSION), 6.8, O::Force),
        bias(JET, 0.84, O::Effort),
        bias(JET, 0.38, O::Impulse),
        change(JET, vec![above(S::Velocity, 1.08)], 4),
        bias(COAST, 1.7, O::Drag),
        bias(COAST, -0.64, O::Effort),
        change(COAST, vec![below(S::Velocity, 0.31)], 3),
        change(JET | COAST, vec![gate(S::Target, 0.001, 0.54)], 5),
        // Stay mantle-first in the local bank frame. A half roll during
        // braking turns the whole arm fan toward the fish. Require both
        // the rotation and loss of speed before the strike can start.
        bias(BRAKE, 5.4, O::Drag),
        bias(BRAKE, -0.48, O::Effort),
        rule(
            BRAKE,
            vec![below(S::ModeTime, HALF_TURN - 0.0001)],
            S::Constant,
            None,
            PI / HALF_TURN,
            O::Roll,
        ),
        change(
            BRAKE,
            vec![above(S::ModeTime, HALF_TURN), below(S::Velocity, 0.21)],
            6,
        ),
        limited(
            drive(BRAKE | REACH, S::TargetX, -11., O::Bank),
            -FRAC_PI_2,
            FRAC_PI_2,
        ),
        limited(
            drive(BRAKE | REACH, S::TargetZ, 0.93, O::Pitch),
            -0.48,
            0.48,
        ),
        rule(REACH, vec![], S::TargetX, Some(AGILITY), 20., O::X),
        rule(REACH, vec![], S::TargetY, Some(AGILITY), 21., O::Y),
        rule(REACH, vec![], S::TargetZ, Some(AGILITY), 22., O::Z),
        bias(REACH, 3., O::Drag),
        bias(REACH, 0.22, O::Effort),
        // Only the solver can award the target inside capture_radius.
        // A failed claim leaves the fish free to outrun the closing arms.
        bias(REACH, 1., O::Capture),
        change(
            REACH,
            vec![above(S::Target, 0.49), above(S::Velocity, 0.55)],
            8,
        ),
        change(REACH, vec![above(S::ModeTime, 0.67)], 8),
        change(REACH, vec![above(S::Target, 0.72)], 8),
        change(REACH, vec![below(S::Target, 0.0001)], 8),
        drive(REACH, S::Captured, 1., O::Mode(7)),
        bias(GRIP, 5.2, O::Drag),
        bias(GRIP, -0.71, O::Effort),
        // Complete the roll as the tips uncurl. Hold the prey for half a
        // second before releasing it and swimming on.
        rule(
            GRIP | MISS,
            vec![gate(S::ModeTime, 0.192, 0.192 + HALF_TURN - 0.0001)],
            S::Constant,
            None,
            PI / HALF_TURN,
            O::Roll,
        ),
        rule(
            GRIP,
            vec![above(S::ModeTime, 0.5)],
            S::Constant,
            None,
            1.,
            O::Release,
        ),
        change(GRIP, vec![above(S::ModeTime, 0.5)], 10),
        bias(LEAVE | ESCAPE, 1., O::Release),
        // An interruption can strand the mantle partway through either turn.
        drive(ESCAPE | LEAVE | WATCH, S::RollError, -3.5, O::Roll),
        rule(MISS, vec![], S::Target, Some(CAUTION), -1.5, O::Force),
        bias(MISS, 1.6, O::Drag),
        bias(MISS, 0.22, O::Bank),
        change(
            MISS,
            vec![above(S::ModeTime, 0.45), above(S::Target, 1.18)],
            1,
        ),
        change(
            MISS,
            vec![above(S::ModeTime, 0.45), below(S::Target, 0.0001)],
            1,
        ),
        change(MISS, vec![below(S::Stamina, 0.53)], 10),
        rule(
            SEARCH | MISS,
            vec![],
            S::Obstacle,
            Some(CAUTION),
            2.2,
            O::Force,
        ),
        limited(drive(SEARCH | MISS, S::Current, 0.15, O::X), -0.36, 0.36),
        drive(SEARCH | MISS, S::Surface, -5., O::Y),
        bias(SEARCH | MISS, -1.42, O::Y),
        rule(
            HUNT,
            vec![above(S::Surface, -0.06)],
            S::Constant,
            None,
            -3.2,
            O::Y,
        ),
        rule(
            ARRIVE | HUNT,
            vec![below(S::Ledge, 0.09)],
            S::Constant,
            None,
            4.,
            O::Y,
        ),
        // Vortex, lightning and pointer flicks interrupt any hunt.
        change(HUNT, vec![above(S::Flash, 0.4)], 9),
        change(HUNT, vec![above(S::Vorticity, 0.35)], 9),
        change(HUNT, vec![below(S::Vorticity, -0.35)], 9),
        change(
            HUNT,
            vec![gate(S::Pointer, 0.001, 0.84), above(S::PointerSpeed, 0.1)],
            9,
        ),
        change(ARRIVE | HUNT | ESCAPE, vec![below(S::FluidDepth, 12.)], 10),
        bias(ESCAPE, 1.4, O::Effort),
        bias(ESCAPE, 0.82, O::Impulse),
        rule(
            ESCAPE,
            vec![gate(S::Pointer, 0.001, 1.)],
            S::Pointer,
            Some(CAUTION),
            -5.,
            O::Force,
        ),
        drive(ESCAPE, S::Edge, 5.2, O::Force),
        change(ESCAPE, vec![above(S::Velocity, 1.45)], 10),
        // Keep moving through the margin after the probe runs out of water.
        rule(LEAVE, vec![], S::Edge, Some(ENERGY), 3.6, O::Force),
        bias(LEAVE, 1.65, O::Drag),
        bias(LEAVE, 0.38, O::Effort),
        drive(LEAVE, S::Surface, -7., O::Y),
        bias(LEAVE, -1.42, O::Y),
        limited(
            drive(
                ARRIVE | STALK | JET | COAST | ESCAPE | LEAVE,
                S::Vx,
                -5.,
                O::Bank,
            ),
            -FRAC_PI_2,
            FRAC_PI_2,
        ),
        limited(drive(GRIP, S::Vx, -14., O::Bank), -FRAC_PI_2, FRAC_PI_2),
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
        p.rules.push(bias(JET | ESCAPE | LEAVE, -sweep * 2.0, root));
        p.rules.push(bias(BRAKE, -0.7 * sweep, root));
        p.rules.push(bias(REACH, -1.95 * sweep, root));
        p.rules.push(bias(REACH, -0.42, end));
        p.rules.push(bias(GRIP, -2.48 * sweep, root));
        p.rules.push(bias(GRIP, -1.35, end));
        p.rules.push(bias(MISS, 0.76 * sweep, end));
    }
}
