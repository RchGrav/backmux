pub(crate) use fluitty_scene_api::rig::{AgentPopulation, Gate, Output as O, Rule, Sensor as S};

pub(crate) const CURIOSITY: usize = 0;
pub(crate) const AGGRESSION: usize = 1;
pub(crate) const SOCIAL: usize = 2;
pub(crate) const CAUTION: usize = 3;
pub(crate) const ENERGY: usize = 4;
pub(crate) const PREF: usize = 5;
pub(crate) const AGILITY: usize = 7;

pub(crate) const FISH: usize = 0;
pub(crate) const DOLPHIN: usize = 1;
pub(crate) const BIRD: usize = 2;

pub(crate) fn joint(p: &AgentPopulation, name: &str) -> usize {
    p.parts
        .iter()
        .position(|part| part.name == name)
        .unwrap_or_else(|| panic!("{} has no joint named {name}", p.name))
}

pub(crate) fn oscillate(
    p: &mut AgentPopulation,
    name: &str,
    axis: [f32; 3],
    amplitude: f32,
    frequency: f32,
    phase: f32,
) {
    let i = joint(p, name);
    let part = &mut p.parts[i];
    part.axis = axis;
    part.amplitude = amplitude;
    part.frequency = frequency;
    part.phase = phase;
}

pub(crate) fn gate(sensor: S, min: f32, max: f32) -> Gate {
    Gate { sensor, min, max }
}

pub(crate) fn rule(
    mode_mask: u32,
    gates: Vec<Gate>,
    sensor: S,
    trait_index: Option<usize>,
    gain: f32,
    output: O,
) -> Rule {
    Rule {
        mode_mask,
        gates,
        sensor,
        trait_index,
        gain,
        clamp: None,
        output,
    }
}

pub(crate) fn limited(mut rule: Rule, min: f32, max: f32) -> Rule {
    rule.clamp = Some([min, max]);
    rule
}
