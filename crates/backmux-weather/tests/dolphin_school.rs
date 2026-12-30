//! Compare one encounter against the same school without a dolphin and
//! the same swimmer without a target. No agent pose changes after admission.
#[path = "support/motion.rs"]
mod motion;
use backmux_weather::{package, EffectControls, EnvironmentReport};
use fluitty_core::{AgentState, EngineWorld};
use fluitty_scene_api::matter::{Action, MatterScene};
use std::sync::OnceLock;

const DT: u64 = 16_000_000;
const FISH: usize = 0;
const DOLPHIN: usize = 1;

fn rain() -> String {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(88, 28, &[]);
    let mut r = EnvironmentReport {
        rain_flux: 1.,
        precip_rate_scale: 5.,
        humidity: 1.,
        ambient_c: 5.,
        drainage: 2,
        ..Default::default()
    };
    w.apply_environment_report(&r);
    let target = 48. * 176. / 3.;
    for _ in 0..3000 {
        w.step_ns(DT);
        let stock = w.stock();
        if stock.volume + stock.liquid_count as f64 >= target {
            break;
        }
    }
    r.rain_flux = 0.;
    r.precip_rate_scale = 0.;
    w.apply_environment_report(&r);
    for _ in 0..300 {
        w.step_ns(DT);
    }
    assert_eq!(w.stock().liquid_count, 0);
    assert!((w.stock().volume - target).abs() < 16.);
    w.snapshot().unwrap()
}

fn pool(fish: bool, swimmer: bool) -> EngineWorld {
    static WATER: OnceLock<String> = OnceLock::new();
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(88, 28, &[]);
    assert_eq!(
        w.execute(Action::Restore(WATER.get_or_init(rain).clone())),
        1
    );
    let mut b = package(&w.environment_report());
    for (i, p) in b.populations.iter_mut().enumerate() {
        if !(i == FISH && fish || i == DOLPHIN && swimmer) {
            p.count = 0;
        }
    }
    // A compact shoal approaching from the opposite side of a real pool.
    let school = &mut b.populations[FISH];
    school.position = [0.36, -0.38, 1.16];
    school.jitter = [0.31, 0.08, 0.08];
    school.velocity = [-0.22, 0., 0.];
    w.install_package(&b).unwrap();
    w
}

fn span(group: &[AgentState]) -> f32 {
    let (low, high) = group
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), a| {
            (lo.min(a.pos[0]), hi.max(a.pos[0]))
        });
    high - low
}

#[test]
fn the_swimmer_turns_toward_the_fish_and_the_school_splits_then_regroups() {
    let mut strip = motion::Strip::new("dolphin-school");
    let mut w = pool(true, true);
    let mut shoal = pool(true, false);
    let mut alone = pool(false, true);
    let mut scatter = 0;
    let mut spread = 0_f32;
    let mut calm_spread = 0_f32;
    let mut approach = 0_f32;
    let mut coast = 0;
    let mut thrust = 0;
    for frame in 0..=70 {
        w.step_ns(4 * DT);
        shoal.step_ns(4 * DT);
        alone.step_ns(4 * DT);
        let fish = w.agent_states(FISH).unwrap();
        let d = &w.agent_states(DOLPHIN).unwrap()[0];
        let control = shoal.agent_states(FISH).unwrap();
        let solo = &alone.agent_states(DOLPHIN).unwrap()[0];
        assert!(fish.iter().all(|a| a.live) && d.live);
        assert!(control.iter().all(|a| a.live && a.mode != 2));
        assert_eq!(solo.target, None);
        if frame > 0 {
            let (group, id) = d.target.expect("target locked");
            assert_eq!(group, FISH);
            let target = &fish[id];
            let pull = (target.pos[0] - d.pos[0]) * (d.vel[0] - solo.vel[0])
                + (target.pos[1] - d.pos[1]) * (d.vel[1] - solo.vel[1])
                + (target.pos[2] - d.pos[2]) * (d.vel[2] - solo.vel[2]);
            if frame <= 20 {
                approach = approach.max(pull);
            }
        }
        let fleeing = fish.iter().filter(|a| a.mode == 2).count();
        scatter = scatter.max(fleeing);
        coast += control.iter().filter(|a| a.mode == 0).count();
        thrust += control.iter().filter(|a| a.mode == 1).count();
        if frame <= 4 {
            assert_eq!(fleeing, 0);
        }
        spread = spread.max(span(fish));
        calm_spread = calm_spread.max(span(control));
        let caption = match frame {
            0 => "Head-on approach",
            5 => "Closing the gap",
            10 => "First alarm",
            15 => "School turns",
            20 => "Seven fish flee",
            30 => "Opposing escape routes",
            40 => "School splits",
            55 => "Falling back",
            70 => "Regrouping",
            _ => continue,
        };
        eprintln!(
            "{frame} flee {fleeing} spread {:.3} control {:.3} approach {approach}",
            span(fish),
            span(control)
        );
        strip.frame(&mut w, caption);
    }
    let fish = w.agent_states(FISH).unwrap();
    assert!(coast > 0 && thrust > 0);
    assert!(approach > 0.01);
    assert_eq!(scatter, fish.len());
    assert!(spread > 2. * calm_spread);
    assert!(span(fish) < 0.5 * spread && fish.iter().any(|a| a.mode != 2));
    strip.finish();
}
