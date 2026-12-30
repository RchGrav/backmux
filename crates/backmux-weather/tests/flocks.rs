//! Sequence boundaries are crossings, changes of direction and flock events.
#[path = "support/motion.rs"]
mod motion;

use backmux_weather::{package, EnvironmentReport};
use fluitty_core::{AgentState, EngineWorld};

const DT: u64 = 16_000_000;
const GULL: usize = 2;
const SWALLOW: usize = 3;
const AIRCRAFT: usize = 6;

fn scene(subject: usize, passing_gull: bool) -> EngineWorld {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(80, 30, &[]);
    let mut b = package(&EnvironmentReport::default());
    for (i, p) in b.populations.iter_mut().enumerate() {
        if i != subject {
            p.count = 0;
        }
    }
    if passing_gull {
        let p = &mut b.populations[GULL];
        p.count = 1;
        p.position = [0.32, 0.65, 2.45];
        p.jitter = [0.; 3];
        p.velocity = [0.3, -0.5, 0.4];
    }
    w.install_package(&b).unwrap();
    w
}

fn distance(a: &AgentState, b: &AgentState) -> f32 {
    let [x, y, z] = std::array::from_fn(|i| a.pos[i] - b.pos[i]);
    x.hypot(y).hypot(z)
}

#[test]
fn swallows_bank_together_then_regroup_after_the_turn() {
    let mut w = scene(SWALLOW, false);
    let mut stage = 0;
    let mut strip = motion::Strip::new("swallow-flock");
    let mut spacing = f32::MAX;
    for _ in 0..550 {
        w.step_ns(DT);
        let flock = w.agent_states(SWALLOW).unwrap();
        assert_eq!(flock.len(), 3);
        for (i, bird) in flock.iter().enumerate() {
            assert!(bird.live && bird.mode != 2);
            for other in &flock[..i] {
                let d = distance(bird, other);
                spacing = spacing.min(d);
                assert!(d < 1.4, "flock dispersed by {d}");
            }
        }
        let first = &flock[0];
        let label = match stage {
            0 if first.mode == 0 => "glide",
            1 if first.pos[0] < 0. && first.bank > 0.4 => "bank",
            2 if first.mode == 1 && flock[1].mode == 0 => "split climb",
            3 if flock.iter().any(|a| a.mode == 4) => "avoid",
            4 if flock.iter().all(|a| a.vel[0] > 0.) => "reverse",
            5 if first.pos[0] > -0.58 && first.bank < -0.65 => "flyby",
            6 if first.pos[0] > 0. && flock.iter().all(|a| a.mode == 0) => "regroup",
            7 if flock.iter().all(|a| a.vel[0] < -0.2) => "return",
            _ => continue,
        };
        strip.frame(&mut w, label);
        stage += 1;
        if stage == 8 {
            break;
        }
    }
    assert_eq!(stage, 8);
    assert!(spacing > 0.1, "closest approach {spacing}");
    strip.finish();
}

#[test]
fn a_passing_gull_makes_the_closest_swallow_break_formation() {
    let mut open = scene(SWALLOW, false);
    let mut traffic = scene(SWALLOW, true);
    for tick in 0..40 {
        open.step_ns(DT);
        traffic.step_ns(DT);
        let flock = traffic.agent_states(SWALLOW).unwrap();
        if tick == 0 {
            assert_eq!(open.agent_states(SWALLOW).unwrap()[0].mode, 0);
            assert_eq!(flock[0].target, Some((GULL, 0)));
            assert_eq!(flock[0].mode, 4);
            assert_eq!(flock[1].mode, 0);
        }
        assert!(flock.iter().all(|a| a.mode != 2));
    }
    let banked = &traffic.agent_states(SWALLOW).unwrap()[0];
    let calm = &open.agent_states(SWALLOW).unwrap()[0];
    assert!(distance(banked, calm) > 0.1);
}

// Compare the same lateral displacement on two rightward passes, using
// the engine's projected samples, including bone transforms and LOD.
fn image(w: &EngineWorld) -> (f32, usize) {
    let mut pixels = Vec::new();
    let start = w.collect_active_projected(None, &mut pixels, |x, y| {
        ((x * 8.) as u32, (y * 16.) as u32)
    });
    let rig = &pixels[start..];
    assert!(!rig.is_empty());
    (
        rig.iter().map(|p| p.x_px as f32).sum::<f32>() / rig.len() as f32,
        rig.len(),
    )
}

#[test]
fn aircraft_moves_faster_across_the_viewer_during_the_near_pass() {
    let mut w = scene(AIRCRAFT, false);
    let mut strip = motion::Strip::new("aircraft-parallax");
    let mut stage = 0;
    let mut far = [0.; 2];
    let mut near = [0.; 2];
    let mut horizon = 0;
    for _ in 0..900 {
        w.step_ns(DT);
        let a = &w.agent_states(AIRCRAFT).unwrap()[0];
        let [x, _, z] = a.pos;
        let vx = a.vel[0];
        assert!(a.live && z > 0.5);
        let label = match stage {
            0 if z > 5.5 => "horizon",
            1 if x > -0.24 => {
                (far[0], horizon) = image(&w);
                "far entry"
            }
            2 if x > 0.24 => {
                far[1] = image(&w).0;
                "far exit"
            }
            3 if vx < -0.7 && a.bank > 0.2 => "bank",
            4 if z < 1.4 && x > -0.24 && vx > 0. => {
                let (left, detail) = image(&w);
                assert!(detail > 5 * horizon);
                near[0] = left;
                "near entry"
            }
            5 if x > 0.24 && vx > 0. => {
                near[1] = image(&w).0;
                "near exit"
            }
            6 if x < 0. && vx < 0. && a.vel[2] > 0. => "climb away",
            7 if z > 4. && vx > 0. => "recede",
            _ => continue,
        };
        strip.frame(&mut w, label);
        stage += 1;
        if stage == 8 {
            break;
        }
    }
    assert_eq!(stage, 8);
    let (approach, flyby) = (far[1] - far[0], near[1] - near[0]);
    eprintln!("aircraft motion, far {approach} px vs near {flyby} px");
    assert!(
        approach > 0. && flyby > 2.5 * approach,
        "far {approach} px vs near {flyby} px"
    );
    strip.finish();
}
