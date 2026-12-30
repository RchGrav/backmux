//! Swimming policies. Depth gates use water-column dots. Steering distances
//! use camera units, with positive surface height in air and positive Y up.
use crate::policy::*;

const ANY: u32 = 0;
const CRUISE: u32 = 1;
const LEAVE: u32 = 1 << 5;
const CAUGHT: u32 = 1 << 6;
const MAX: f32 = 10_000.0;

fn below(sensor: S, value: f32) -> Gate {
    gate(sensor, -MAX, value)
}

fn above(sensor: S, value: f32) -> Gate {
    gate(sensor, value, MAX)
}

fn change(mask: u32, gates: Vec<Gate>, mode: u8) -> Rule {
    rule(mask, gates, S::Constant, None, 1.0, O::Mode(mode))
}

fn push(mask: u32, condition: Gate, gain: f32, output: O) -> Rule {
    rule(mask, vec![condition], S::Constant, None, gain, output)
}

// Damping and steering recovery belong to the engine. Apply torque only
// while the current grips the animal. A dazed swimmer keeps drifting after
// release and regains its stroke before it can attempt another dive.
fn outlet(p: &mut AgentPopulation, shallow: f32) {
    p.rules.extend([
        // Coast through release, then right the body along the shorter arc.
        // Correct roll independently of bank so a turn still leans naturally.
        rule(
            !CAUGHT,
            vec![below(S::Dizziness, 0.5)],
            S::RollError,
            None,
            -3.5,
            O::Roll,
        ),
        rule(CAUGHT, vec![], S::Dizziness, None, -0.8, O::Effort),
        rule(CAUGHT, vec![], S::Vorticity, None, 0.22, O::Bank),
        limited(rule(CAUGHT, vec![], S::Current, None, 2.1, O::X), -4.0, 4.0),
        change(LEAVE, vec![above(S::FluidDepth, shallow + 2.0)], 0),
        change(CAUGHT, vec![below(S::Dizziness, 0.12)], 0),
        change(ANY, vec![above(S::Vorticity, 0.05)], 6),
        change(ANY, vec![below(S::Vorticity, -0.05)], 6),
        change(ANY, vec![below(S::FluidDepth, shallow)], 5),
        rule(LEAVE, vec![], S::Edge, None, 1.3, O::Force),
        rule(LEAVE, vec![], S::Constant, None, 1.15, O::Drag),
        push(LEAVE, above(S::FluidDepth, 0.1), 0.6, O::Effort),
        // A stranded animal crosses the edge by successive short hops.
        push(LEAVE, below(S::FluidDepth, 0.1), -9.8, O::Y),
        rule(
            LEAVE,
            vec![below(S::FluidDepth, 0.1), below(S::Ledge, 0.07)],
            S::Constant,
            None,
            22.0,
            O::Y,
        ),
    ]);
}

// Hold a band in depth while banking through the turns. The same lateral
// rule works after reflection because it measures the swimmer's velocity.
fn patrol(p: &mut AgentPopulation, mask: u32, z: f32, turn: f32, stroke: f32) {
    p.rules.extend([
        rule(mask, vec![], S::Depth, None, -1.5, O::Z),
        rule(mask, vec![], S::Constant, None, 1.5 * z, O::Z),
        rule(mask, vec![], S::Vz, None, -1.4, O::Z),
        limited(rule(mask, vec![], S::Current, None, 0.16, O::X), -0.3, 0.3),
        rule(
            mask,
            vec![below(S::Vx, -0.001)],
            S::Constant,
            Some(ENERGY),
            -stroke,
            O::X,
        ),
        rule(
            mask,
            vec![above(S::Vx, -0.0009)],
            S::Constant,
            Some(ENERGY),
            stroke,
            O::X,
        ),
        push(mask, above(S::X, turn), -5.6, O::X),
        push(mask, below(S::X, -turn), 5.6, O::X),
        rule(mask, vec![], S::Obstacle, Some(CAUTION), 4.4, O::Force),
        limited(rule(mask, vec![], S::Vz, None, -0.36, O::Bank), -0.45, 0.45),
        push(ANY, below(S::Vx, -0.001), std::f32::consts::PI, O::Yaw),
    ]);
}

pub(crate) fn dolphin(p: &mut AgentPopulation) {
    const DIVE: u32 = 1 << 1;
    const RUSH: u32 = 1 << 2;
    const AIR: u32 = 1 << 3;
    const BREATHE: u32 = 1 << 4;
    const UNDER_ICE: u32 = 1 << 10;
    const SWIM: u32 = CRUISE | DIVE | RUSH | BREATHE;
    p.traits = [0.67, 0.08, 0.55, 0.86, 0.87, 0.57, 1.0, 0.76];
    p.spread = [0.16, 0.04, 0.22, 0.1, 0.12, 0.14, 0.1, 0.14];
    p.position = [-1.05, -0.74, 1.08];
    p.velocity = [0.51, 0.0, 0.0];
    p.jitter = [0.09, 0.03, 0.06];
    p.contact_impulse = 0.65;
    p.target_population = Some(FISH);
    p.despawn_margin = Some(18.0);
    // Angular momentum falls away before the swimmer regains its bearings.
    p.angular_damping = 2.35;
    p.dizziness_decay = 1.92;
    p.spawn_gates = vec![
        above(S::FluidDepth, 30.0),
        below(S::Crust, 0.349),
        gate(S::Vorticity, -0.05, 0.05),
    ];

    let vertical = [0.0, 0.0, 1.0];
    oscillate(p, "peduncle", vertical, 0.23, 1.15, 0.0);
    oscillate(p, "near-fluke", vertical, 0.32, 1.15, -1.2);
    oscillate(p, "far-fluke", vertical, 0.32, 1.15, -1.2);
    oscillate(p, "near-flipper", [1.0, 0.0, 0.0], 0.22, 0.57, 0.7);
    oscillate(p, "far-flipper", [1.0, 0.0, 0.0], -0.22, 0.57, 0.7);
    let flipper = joint(p, "near-flipper");
    let tail = joint(p, "peduncle");
    let far = joint(p, "far-flipper");
    patrol(p, SWIM | UNDER_ICE, 1.08, 0.97, 0.66);
    p.rules.extend([
        rule(CRUISE, vec![], S::Constant, Some(PREF), -2.8, O::Y),
        rule(CRUISE, vec![], S::Surface, None, -7.6, O::Y),
        rule(CRUISE | BREATHE, vec![], S::Constant, None, 1.18, O::Drag),
        rule(CRUISE, vec![], S::Vy, None, -2.3, O::Y),
        rule(
            CRUISE,
            vec![],
            S::Turbulence,
            Some(CURIOSITY),
            0.25,
            O::Force,
        ),
        // A close school draws an inquisitive swimmer away from its lane.
        rule(
            CRUISE,
            vec![gate(S::Target, 0.001, 0.68)],
            S::Target,
            Some(CURIOSITY),
            1.1,
            O::Force,
        ),
        push(SWIM, below(S::Ledge, 0.08), 6.0, O::Y),
        limited(
            rule(SWIM | AIR, vec![], S::Vy, None, 0.37, O::Bank),
            -1.22,
            1.22,
        ),
        limited(rule(ANY, vec![], S::Vz, None, 0.5, O::Pitch), -0.46, 0.46),
        limited(
            rule(SWIM, vec![], S::Vy, None, -0.1, O::Joint(flipper)),
            -0.27,
            0.27,
        ),
        // Restlessness builds faster in curious swimmers. A scare can
        // shorten the rest between leaps, but cannot waive the depth gate.
        rule(
            CRUISE,
            vec![
                above(S::FluidDepth, 26.0),
                above(S::Stamina, 0.55),
                below(S::Crust, 0.349),
            ],
            S::Breath,
            Some(CURIOSITY),
            0.09,
            O::Mode(1),
        ),
        change(
            CRUISE,
            vec![
                above(S::Breath, 3.0),
                above(S::FluidDepth, 26.0),
                above(S::Arousal, 0.78),
                above(S::Stamina, 0.8),
                below(S::Crust, 0.349),
            ],
            1,
        ),
        rule(DIVE, vec![], S::Constant, None, -2.1, O::Y),
        rule(DIVE, vec![], S::Constant, None, 0.42, O::Effort),
        change(DIVE, vec![below(S::Surface, -0.45)], 2),
        change(DIVE, vec![below(S::Ledge, 0.14)], 2),
        change(DIVE, vec![above(S::Breath, 13.0)], 2),
        // The rush powers the breach from underwater. Above the surface
        // the animal follows its launch velocity until gravity returns it.
        push(RUSH, below(S::Surface, 0.0), 8.2, O::Y),
        rule(RUSH, vec![], S::Constant, None, 1.15, O::Effort),
        // The harder the launch or landing, the higher the spray. Only
        // speed in the direction of the crossing supplies extra energy.
        limited(rule(RUSH, vec![], S::Vy, None, 1.4, O::Impulse), 0., 2.85),
        limited(rule(AIR, vec![], S::Vy, None, -1.4, O::Impulse), 0., 2.85),
        change(RUSH, vec![above(S::Surface, 0.0)], 3),
        rule(AIR, vec![], S::Constant, None, -9.8, O::Y),
        rule(AIR, vec![], S::Constant, None, -0.7, O::Effort),
        change(AIR, vec![below(S::Surface, 0.0), below(S::Vy, 0.0)], 0),
        // Low energy or shallow water means surfacing without a rush.
        change(CRUISE, vec![above(S::Breath, 16.0)], 4),
        change(DIVE | RUSH, vec![below(S::FluidDepth, 25.99)], 4),
        rule(BREATHE, vec![], S::Constant, None, 1.7, O::Y),
        change(BREATHE, vec![above(S::Surface, 0.0)], 0),
        change(SWIM, vec![above(S::Crust, 0.35)], 0),
        rule(
            SWIM,
            vec![above(S::Crust, 0.35), above(S::Surface, -0.22)],
            S::Constant,
            None,
            -10.0,
            O::Y,
        ),
    ]);
    // An oxygen-seeking swimmer noses a solid lid with a gentle impulse.
    // Rebound velocity, rather than a timer, starts the retreat.
    const NOSE: u32 = 1 << 8;
    const REBOUND: u32 = 1 << 9;
    p.rules.extend([
        change(
            CRUISE,
            vec![
                above(S::Crust, 0.35),
                above(S::Breath, 6.),
                below(S::Surface, -0.15),
            ],
            8,
        ),
        rule(NOSE, vec![], S::Constant, None, 1.5, O::Y),
        rule(NOSE, vec![], S::Constant, None, 0.77, O::Bank),
        rule(NOSE, vec![], S::Constant, None, 1.05, O::Drag),
        change(NOSE, vec![below(S::Vy, -0.13), above(S::Surface, -0.08)], 9),
        change(NOSE, vec![below(S::Crust, 0.349)], 0),
        rule(REBOUND, vec![], S::Constant, None, -2.2, O::Y),
        rule(REBOUND, vec![], S::Constant, None, -0.91, O::Bank),
        rule(REBOUND, vec![], S::Constant, None, 0.36, O::Effort),
        change(REBOUND, vec![below(S::Surface, -0.42)], 10),
        change(REBOUND, vec![below(S::Ledge, 0.1)], 10),
        // Seek open water along the underside instead of hitting the same lid again.
        rule(UNDER_ICE, vec![], S::Surface, None, -6., O::Y),
        rule(UNDER_ICE, vec![], S::Vy, None, -2., O::Y),
        rule(UNDER_ICE, vec![], S::Constant, None, -1.9, O::Y),
        rule(UNDER_ICE, vec![], S::Constant, None, 1.2, O::Drag),
        change(UNDER_ICE, vec![below(S::Crust, 0.349)], 0),
    ]);
    // A large swimmer rolls with the local current. Flatten its stroke
    // while held and stop trying to turn once completely disoriented.
    p.rules.extend([
        limited(
            rule(
                CAUGHT,
                vec![below(S::Dizziness, 0.96)],
                S::Vorticity,
                None,
                98.,
                O::Spin,
            ),
            -69.,
            69.,
        ),
        // Counterbank against the current while the vortex rolls the body.
        limited(
            rule(CAUGHT, vec![], S::Vorticity, None, -2.8, O::Bank),
            -1.6,
            1.6,
        ),
        // Brace and beat hard on capture, then take a lopsided stroke.
        rule(CAUGHT, vec![], S::Constant, Some(ENERGY), 1.3, O::Effort),
        rule(CAUGHT, vec![], S::Dizziness, None, -0.9, O::Effort),
        rule(CAUGHT, vec![], S::Current, None, 0.46, O::Joint(flipper)),
        rule(CAUGHT, vec![], S::Current, None, -0.46, O::Joint(far)),
        rule(CAUGHT, vec![], S::Edge, None, -0.85, O::Force),
        rule(CAUGHT, vec![], S::Vy, None, -10.0, O::Y),
        rule(CAUGHT, vec![], S::Constant, None, 4.2, O::Drag),
    ]);
    // Bend the back against the floor, flop on the way down and
    // splay the flippers each time the belly hits dry ground.
    p.rules.extend([
        limited(
            rule(
                LEAVE,
                vec![below(S::FluidDepth, 0.1)],
                S::Vy,
                None,
                0.53,
                O::Bank,
            ),
            -0.65,
            0.65,
        ),
        limited(
            rule(
                LEAVE,
                vec![below(S::FluidDepth, 0.1)],
                S::Vy,
                None,
                -0.45,
                O::Joint(tail),
            ),
            -0.4,
            0.4,
        ),
        rule(
            LEAVE,
            vec![below(S::FluidDepth, 0.1), below(S::Ledge, 0.075)],
            S::Constant,
            None,
            0.88,
            O::Joint(flipper),
        ),
    ]);
    outlet(p, 15.0);
    // After a tumble, coast until steering returns. Residual circulation
    // must not restart the spin the moment dizziness starts falling.
    const DAZED: u32 = 1 << 7;
    p.rules.extend([
        change(
            CAUGHT,
            vec![above(S::Dizziness, 0.96), above(S::FluidDepth, 15.)],
            7,
        ),
        change(
            DAZED,
            vec![above(S::Dizziness, 0.12), above(S::FluidDepth, 15.)],
            7,
        ),
        change(
            DAZED,
            vec![below(S::Dizziness, 0.12), above(S::FluidDepth, 15.)],
            0,
        ),
        rule(DAZED, vec![], S::Dizziness, None, 0.55, O::Joint(tail)),
        rule(DAZED, vec![], S::Dizziness, None, -0.8, O::Effort),
        rule(DAZED, vec![], S::Constant, None, 2.0, O::Drag),
    ]);
}

pub(crate) fn fish(p: &mut AgentPopulation) {
    const BURST: u32 = 1 << 1;
    const FLEE: u32 = 1 << 2;
    const SCHOOL: u32 = CRUISE | BURST;
    const SWIM: u32 = SCHOOL | FLEE;
    p.traits = [0.48, 0.12, 0.84, 0.85, 0.66, 0.61, 0.95, 0.8];
    p.spread = [0.3, 0.08, 0.14, 0.14, 0.18, 0.22, 0.18, 0.16];
    p.position = [-0.3, -0.9, 1.16];
    p.velocity = [0.29, 0.0, 0.0];
    p.jitter = [0.66, 0.05, 0.1];
    p.contact_impulse = 0.08;
    p.target_population = Some(DOLPHIN);
    p.despawn_margin = Some(10.0);
    p.spawn_gates = vec![
        above(S::FluidDepth, 15.0),
        below(S::Crust, 0.35),
        gate(S::Vorticity, -0.05, 0.05),
    ];

    let lateral = [0.0, 1.0, 0.0];
    oscillate(p, "peduncle", lateral, 0.26, 2.6, 0.0);
    oscillate(p, "tail", lateral, 0.54, 2.6, -0.95);
    oscillate(p, "pectoral-fin", lateral, 0.31, 1.58, 0.5);
    oscillate(p, "gill-cover", lateral, 0.11, 1.22, -0.4);
    oscillate(p, "jaw", [0.0, 0.0, 1.0], 0.055, 1.22, 0.0);
    let dorsal = joint(p, "dorsal-fin");
    patrol(p, SWIM, 1.16, 0.91, 0.22);
    p.rules.extend([
        // Match the school's velocity without accelerating the entire school.
        // Separation is a sum of inverse distances and needs a force limit.
        rule(SCHOOL, vec![], S::Cohesion, Some(SOCIAL), 2.8, O::Force),
        rule(SCHOOL, vec![], S::Alignment, Some(SOCIAL), 1.45, O::Force),
        rule(SCHOOL, vec![], S::Velocity, Some(SOCIAL), -1.45, O::Force),
        limited(
            rule(SWIM, vec![], S::Separation, Some(CAUTION), 0.055, O::Force),
            -0.36,
            0.36,
        ),
        rule(
            SCHOOL,
            vec![],
            S::Turbulence,
            Some(CURIOSITY),
            0.24,
            O::Force,
        ),
        rule(SWIM, vec![], S::Constant, Some(PREF), -2.1, O::Y),
        rule(SWIM, vec![], S::Surface, None, -10.0, O::Y),
        rule(SWIM, vec![], S::Vy, None, -2.4, O::Y),
        push(SWIM, above(S::Surface, -0.07), -3.0, O::Y),
        push(SWIM, below(S::Ledge, 0.06), 3.4, O::Y),
        limited(rule(SWIM, vec![], S::Vy, None, 0.85, O::Pitch), -0.6, 0.6),
        // Burst until moving briskly, then coast until another tail kick
        // is needed. Individual stamina and stroke strength break lockstep.
        rule(CRUISE, vec![], S::Constant, None, 1.7, O::Drag),
        rule(CRUISE, vec![], S::Constant, None, -0.32, O::Effort),
        change(
            CRUISE,
            vec![below(S::Velocity, 0.21), above(S::Stamina, 0.32)],
            1,
        ),
        rule(BURST, vec![], S::Constant, Some(AGILITY), 0.92, O::Effort),
        rule(BURST, vec![], S::Velocity, Some(ENERGY), 2.2, O::Force),
        change(BURST, vec![above(S::Velocity, 0.47)], 0),
        change(BURST, vec![below(S::Stamina, 0.22)], 0),
        // A nearby dolphin scatters the school. Hysteresis keeps fish
        // clear before they resume following their neighbours.
        change(SCHOOL, vec![gate(S::Target, 0.001, 0.58)], 2),
        change(FLEE, vec![above(S::Target, 0.84)], 0),
        change(FLEE, vec![below(S::Target, 0.0009)], 0),
        rule(FLEE, vec![], S::Target, Some(CAUTION), -4.5, O::Force),
        limited(
            rule(FLEE, vec![], S::Vy, Some(AGILITY), 0.84, O::Bank),
            -0.51,
            0.51,
        ),
        rule(FLEE, vec![], S::Constant, None, 1.72, O::Drag),
        push(SWIM, below(S::Depth, 0.98), 3.5, O::Z),
        push(SWIM, above(S::Depth, 1.48), -3.5, O::Z),
        // Fish on either side of a closing snout peel away in depth.
        rule(
            FLEE,
            vec![above(S::Vz, 0.)],
            S::Constant,
            Some(AGILITY),
            0.79,
            O::Z,
        ),
        rule(
            FLEE,
            vec![below(S::Vz, -0.0001)],
            S::Constant,
            Some(AGILITY),
            -0.79,
            O::Z,
        ),
        rule(FLEE, vec![], S::Constant, None, 1.28, O::Effort),
        rule(FLEE, vec![], S::Constant, None, 0.19, O::Joint(dorsal)),
        rule(
            SWIM,
            vec![above(S::PointerSpeed, 0.5), gate(S::Pointer, 0.01, 0.37)],
            S::Pointer,
            Some(CAUTION),
            -3.0,
            O::Force,
        ),
    ]);
    p.rules.extend([
        limited(
            rule(CAUGHT, vec![], S::Vorticity, None, 19., O::Spin),
            -18.,
            18.,
        ),
        rule(CAUGHT, vec![], S::Edge, None, 0.6, O::Force),
        rule(CAUGHT, vec![], S::Constant, None, 0.84, O::Drag),
    ]);
    outlet(p, 10.0);
}
