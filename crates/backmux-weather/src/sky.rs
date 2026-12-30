//! Only the wing beat uses a periodic actuator. Lift, prey and reserves
//! determine when to coast, pursue, retreat or fold up on a ledge.
use crate::policy::*;
use std::f32::consts::PI;

const GLIDE: u32 = 1;
const CLIMB: u32 = 2;
const DIVE: u32 = 4;
const PERCH: u32 = 8;
const EVADE: u32 = 16;
const RECOVER: u32 = 32;
const FREE: u32 = GLIDE | CLIMB;
const AIR: u32 = FREE | DIVE | EVADE | RECOVER;
const FAR: f32 = 1e5;

fn bias(mask: u32, gain: f32, output: O) -> Rule {
    rule(mask, vec![], S::Constant, None, gain, output)
}
fn change(mask: u32, gates: Vec<Gate>, mode: u8) -> Rule {
    rule(mask, gates, S::Constant, None, 1., O::Mode(mode))
}
fn pose(p: &mut AgentPopulation, mask: u32, bones: &[(&str, f32)]) {
    for &(name, angle) in bones {
        p.rules.push(bias(mask, angle, O::Joint(joint(p, name))));
    }
}

fn flight(p: &mut AgentPopulation, mask: u32, turn: f32) {
    p.rules.extend([
        limited(
            rule(mask, vec![], S::Wind, Some(PREF), 0.012, O::Force),
            -0.62,
            0.62,
        ),
        limited(
            rule(mask, vec![], S::Turbulence, Some(AGILITY), 0.014, O::Force),
            -0.3,
            0.3,
        ),
        limited(rule(mask, vec![], S::Vx, None, -0.29, O::Bank), -0.65, 0.65),
        limited(rule(mask, vec![], S::Vy, None, 0.34, O::Pitch), -0.85, 0.85),
        rule(mask, vec![gate(S::X, turn, FAR)], S::X, None, -1.7, O::X),
        rule(mask, vec![gate(S::X, -FAR, -turn)], S::X, None, -1.7, O::X),
        rule(
            mask,
            vec![gate(S::Vx, -FAR, -0.0001)],
            S::Constant,
            None,
            PI,
            O::Yaw,
        ),
        rule(
            mask,
            vec![gate(S::Vx, 0., FAR)],
            S::Constant,
            Some(ENERGY),
            0.48,
            O::X,
        ),
        rule(
            mask,
            vec![gate(S::Vx, -FAR, -0.0001)],
            S::Constant,
            Some(ENERGY),
            -0.48,
            O::X,
        ),
        rule(
            mask,
            vec![gate(S::Depth, 0., 0.8)],
            S::Constant,
            None,
            3.8,
            O::Z,
        ),
        rule(
            mask,
            vec![gate(S::Depth, 8.5, FAR)],
            S::Constant,
            None,
            -2.4,
            O::Z,
        ),
        rule(
            mask,
            vec![gate(S::Vz, -FAR, 0.)],
            S::Constant,
            Some(CURIOSITY),
            -0.51,
            O::Z,
        ),
        rule(
            mask,
            vec![gate(S::Vz, 0.0001, FAR)],
            S::Constant,
            Some(CAUTION),
            0.46,
            O::Z,
        ),
    ]);
}

pub(crate) fn gull(p: &mut AgentPopulation) {
    p.traits = [0.87, 0.69, 0.43, 0.69, 0.74, 0.66, 1., 0.66];
    p.spread = [0.12, 0.24, 0.25, 0.25, 0.17, 0.18, 0.12, 0.15];
    p.position = [-0.75, 0.52, 1.45];
    p.velocity = [0.47, -0.05, -0.21];
    p.jitter = [0.45, 0.22, 0.28];
    p.target_population = Some(FISH);
    p.contact_impulse = 0.32;
    wings(p, 2.75);
    pose(
        p,
        PERCH,
        &[
            ("near-wing", 0.41),
            ("near-wrist", -0.32),
            ("far-wing", 2.12),
            ("far-wrist", 0.44),
            ("feet", 1.36),
            ("head", 0.3),
        ],
    );
}
pub(crate) fn swallow(p: &mut AgentPopulation) {
    p.traits = [0.68, 0.29, 0.78, 0.87, 0.9, 0.48, 0.9, 0.94];
    p.spread = [0.23, 0.16, 0.2, 0.11, 0.09, 0.23, 0.12, 0.05];
    p.position = [0.61, 0.48, 2.55];
    p.velocity = [-0.7, 0.1, -0.3];
    p.jitter = [0.72, 0.2, 0.61];
    p.target_population = Some(BIRD);
    wings(p, 4.7);
    pose(
        p,
        PERCH,
        &[
            ("near-wing", 0.82),
            ("near-wrist", 2.55),
            ("far-wing", 2.48),
            ("far-wrist", 2.68),
            ("tail-far", 0.18),
            ("tail-near", -0.41),
            ("feet", 1.03),
        ],
    );
}
fn wings(p: &mut AgentPopulation, hz: f32) {
    for (root, wrist, phase) in [
        ("near-wing", "near-wrist", 0.),
        ("far-wing", "far-wrist", PI),
    ] {
        oscillate(p, root, [0.28, 0., 0.96], 0.77, hz, phase);
        oscillate(p, wrist, [0., 0.28, 0.96], 0.49, hz, phase - 0.96);
    }
    oscillate(p, "head", [0., 0.6, 0.8], 0., 0., 0.);
    let head = O::Joint(joint(p, "head"));
    flight(p, AIR, 0.93);
    p.rules.extend([
        bias(AIR, 0.64, O::Drag),
        rule(FREE, vec![], S::Cohesion, Some(SOCIAL), 0.38, O::Force),
        rule(FREE, vec![], S::Alignment, Some(SOCIAL), 0.4, O::Force),
        limited(
            rule(AIR, vec![], S::Separation, Some(AGGRESSION), 0.24, O::Force),
            -0.46,
            0.46,
        ),
        rule(AIR, vec![], S::Obstacle, Some(CAUTION), 2.1, O::Force),
        limited(
            rule(AIR, vec![], S::Updraft, Some(PREF), 0.025, O::Y),
            -0.4,
            1.9,
        ),
        rule(AIR, vec![gate(S::Y, 0.55, FAR)], S::Y, None, -1.4, O::Y),
        bias(GLIDE, -1., O::Effort),
        bias(GLIDE, -0.26, O::Y),
        rule(CLIMB, vec![], S::Constant, Some(ENERGY), 1.28, O::Y),
        change(GLIDE, vec![gate(S::Y, -FAR, -0.06)], 1),
        change(CLIMB, vec![gate(S::Y, 0.39, FAR)], 0),
        change(CLIMB, vec![gate(S::Updraft, 12., FAR)], 0),
        limited(
            rule(FREE, vec![], S::Target, Some(CURIOSITY), -0.3, head),
            -0.65,
            0.,
        ),
        rule(
            FREE,
            vec![gate(S::Pointer, 0.005, 0.55)],
            S::Pointer,
            Some(CURIOSITY),
            1.3,
            O::Force,
        ),
        // A rested hunter commits, then has to regain height before trying again.
        rule(
            FREE,
            vec![
                gate(S::Target, 0.18, 2.1),
                gate(S::Stamina, 0.53, FAR),
                gate(S::Y, 0.18, FAR),
                gate(S::Updraft, -FAR, 8.),
            ],
            S::Constant,
            Some(CURIOSITY),
            0.94,
            O::Mode(2),
        ),
        rule(DIVE, vec![], S::Target, Some(CURIOSITY), 2.7, O::Force),
        bias(DIVE, -0.86, O::Effort),
        bias(DIVE, -0.52, head),
        change(DIVE, vec![gate(S::Target, 0., 0.14)], 5),
        change(DIVE, vec![gate(S::Target, 2.5, FAR)], 5),
        change(
            DIVE,
            vec![gate(S::Surface, -FAR, 0.03), gate(S::FluidDepth, 0.1, FAR)],
            5,
        ),
        change(DIVE, vec![gate(S::Updraft, 20., FAR)], 5),
        limited(
            rule(
                DIVE,
                vec![gate(S::Updraft, 20., FAR)],
                S::Updraft,
                None,
                9.,
                O::Spin,
            ),
            0.,
            18.,
        ),
        bias(RECOVER, 0.66, O::Effort),
        bias(RECOVER, 1.74, O::Y),
        bias(RECOVER, 0.86, O::Bank),
        bias(RECOVER, 0.56, head),
        change(
            RECOVER,
            vec![gate(S::Vy, 0.26, FAR), gate(S::Y, 0.08, FAR)],
            1,
        ),
        change(
            FREE,
            vec![
                gate(S::Ledge, -0.01, 0.045),
                gate(S::Vy, -0.6, 0.),
                gate(S::Wind, 0., 2.0),
            ],
            3,
        ),
        bias(PERCH, -1., O::Effort),
        bias(PERCH, 19., O::Drag),
        rule(
            PERCH,
            vec![gate(S::Ledge, -0.1, 0.13)],
            S::Ledge,
            None,
            -31.,
            O::Y,
        ),
        bias(PERCH, 0.69, O::Y),
        change(
            PERCH,
            vec![gate(S::Stamina, 0.94, FAR), gate(S::Target, 0.01, 1.25)],
            1,
        ),
        change(PERCH, vec![gate(S::Wind, 8., FAR)], 1),
        change(PERCH, vec![gate(S::Ledge, 0.13, FAR)], 1),
        change(
            EVADE,
            vec![gate(S::Arousal, 0., 0.28), gate(S::Vy, 0.05, FAR)],
            0,
        ),
        rule(EVADE, vec![], S::Pointer, Some(CAUTION), -3.2, O::Force),
        rule(EVADE, vec![], S::Constant, Some(AGILITY), 1.72, O::Y),
        bias(EVADE, 0.86, O::Effort),
        bias(EVADE, -0.74, O::Bank),
        change(0, vec![gate(S::Flash, 0.1, FAR)], 4),
        change(
            0,
            vec![
                gate(S::Pointer, 0.001, 0.62),
                gate(S::PointerSpeed, 0.5, FAR),
            ],
            4,
        ),
        change(0, vec![gate(S::Separation, 4.1, FAR)], 4),
    ]);

    pose(
        p,
        DIVE,
        &[
            ("near-wing", 0.45),
            ("far-wing", 1.05),
            ("tail-far", 0.13),
            ("tail-near", -0.21),
        ],
    );
    pose(p, RECOVER, &[("tail-near", 0.24), ("tail-far", -0.27)]);
}
pub(crate) fn aircraft(p: &mut AgentPopulation) {
    p.traits = [0.48, 0., 0., 0.94, 0.94, 0.15, 1., 0.2];
    p.spread = [0.12, 0., 0., 0.06, 0.06, 0.05, 0.1, 0.1];
    p.position = [-2.8, 1.1, 6.];
    p.velocity = [1.1, 0., -0.81];
    p.jitter = [0.12, 0.07, 0.3];
    flight(p, 0, 2.4);
    p.rules.extend([
        bias(0, 0.47, O::Drag),
        rule(0, vec![], S::Y, None, -0.91, O::Y),
        bias(0, 0.45, O::Y),
        rule(0, vec![], S::Flash, Some(CAUTION), 0.5, O::Bank),
        rule(0, vec![], S::Obstacle, None, 1.9, O::Force),
    ]);
    for (wing, sign) in [("port-wing", 1.), ("starboard-wing", -1.)] {
        let i = joint(p, wing);
        p.parts[i].axis = [1., 0., 0.];
        p.rules.push(limited(
            rule(0, vec![], S::Turbulence, None, sign * 0.15, O::Joint(i)),
            -0.12,
            0.12,
        ));
    }
}
