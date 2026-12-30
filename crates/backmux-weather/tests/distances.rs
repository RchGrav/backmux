//! Isolate each posed rig at three camera distances. The export is an exact
//! copy of the engine depth buffer samples, before terminal quantization.
use backmux_weather::{package, EnvironmentReport};
use fluitty_core::{EngineWorld, SubpixelSample};
use fluitty_scene_api::package::EffectPackage;
use std::{collections::HashSet, path::Path};

const COLS: u16 = 48;
const ROWS: u16 = 14;
const W: usize = COLS as usize * 8;
const H: usize = ROWS as usize * 16;
const DEPTHS: [(&str, f32); 3] = [("far", 8.), ("mid", 2.5), ("close", 0.55)];

fn capture(subject: &mut EffectPackage, z: f32) -> Vec<SubpixelSample> {
    let mut world = EngineWorld::new(Default::default());
    world.set_viewport(COLS, ROWS);
    subject.populations[0].position = [0., 0., z];
    world.install_package(subject).unwrap();
    let agent = &world.agent_states(0).unwrap()[0];
    assert!(agent.live);
    assert_eq!(agent.pos, [0., 0., z]);
    let mut pixels = Vec::new();
    // Return the full 8 × 16 samples per cell the engine actually rasterized.
    let start = world.collect_active_projected(None, &mut pixels, |x, y| {
        ((x * 8.) as u32, (y * 16.) as u32)
    });
    assert_eq!(start, 0);
    pixels
}

fn save(path: &Path, w: usize, h: usize, bytes: &[u8]) {
    let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut enc = png::Encoder::new(f, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(bytes).unwrap();
    writer.finish().unwrap();
}

fn navigation_lights(subject: &EffectPackage, label: &str, z: f32, lit: &[SubpixelSample]) {
    let mut dark = subject.clone();
    for part in &mut dark.populations[0].parts {
        if part.name.ends_with("-light") || part.name.ends_with("-strobe") {
            part.min_pixels = f32::MAX;
        }
    }
    let base = capture(&mut dark, z);
    if label == "far" {
        assert_eq!(lit, base, "unresolved lights must not flash at the horizon");
        return;
    }
    let mut unlit = vec![None; W * H];
    let index = |p: &SubpixelSample| p.y_px as usize * W + p.x_px as usize;
    for p in &base {
        unlit[index(p)] = Some(p.rgb);
    }
    let mut lights = [0; 3];
    for p in lit {
        if unlit[index(p)] == Some(p.rgb) || p.alpha < 190 {
            continue;
        }
        let [r, g, b] = p.rgb;
        if r > 210 && g < 135 && b < 135 {
            lights[0] += 1;
        }
        if g > 210 && r < 135 && b < 200 {
            lights[1] += 1;
        }
        if p.rgb.iter().all(|v| *v > 230) {
            lights[2] += 1;
        }
    }
    eprintln!("{label} red/green/white navigation samples {lights:?}");
    if label == "close" {
        assert!(
            lights.iter().all(|&n| n > 4),
            "washed-out lights {lights:?}"
        );
    } else {
        assert_ne!(lit, base, "navigation lights must resolve on approach");
    }
}

#[test]
fn all_rigs_resolve_more_detail_as_they_approach() {
    let data = package(&EnvironmentReport::default());
    let dir = std::env::var_os("BACKMUX_RIG_PNG").map(std::path::PathBuf::from);
    assert_eq!(data.populations.len(), 7);
    let stride = W * DEPTHS.len();
    let height = H * data.populations.len();
    let mut sheet = dir.as_ref().map(|_| vec![0; stride * height * 4]);
    for (row, mut pop) in data.populations.into_iter().enumerate() {
        // Pose one member at rest. Admission and hunting require a running
        // world and are separate from this test of the projected geometry.
        let name = pop.name.clone();
        pop.count = 1;
        pop.jitter = [0.; 3];
        pop.spawn_gates.clear();
        pop.target_population = None;
        let mut subject = EffectPackage {
            assets: pop
                .parts
                .iter()
                .map(|part| (part.asset.clone(), data.assets[&part.asset].clone()))
                .collect(),
            populations: vec![pop],
            ..Default::default()
        };
        let mut previous = (0, 0);
        for (column, (label, z)) in DEPTHS.into_iter().enumerate() {
            let pixels = capture(&mut subject, z);
            if name == "aircraft" {
                navigation_lights(&subject, label, z, &pixels);
            }
            let colors = pixels.iter().map(|p| p.rgb).collect::<HashSet<_>>().len();
            let count = pixels.len();
            eprintln!("{name} {label} z={z} samples={count} colors={colors}");
            assert!(count > previous.0 && colors > previous.1, "{name} {label}");
            previous = (count, colors);
            for p in &pixels {
                assert!(
                    (1..W - 1).contains(&(p.x_px as usize)),
                    "{name} clipped at x={}",
                    p.x_px
                );
                assert!(
                    (1..H - 1).contains(&(p.y_px as usize)),
                    "{name} clipped at y={}",
                    p.y_px
                );
            }
            if let (Some(dir), Some(sheet)) = (&dir, &mut sheet) {
                let mut frame = vec![0; 4 * W * H];
                for p in pixels {
                    let x = p.x_px as usize;
                    let y = p.y_px as usize;
                    let i = 4 * (y * W + x);
                    let j = 4 * ((row * H + y) * stride + column * W + x);
                    frame[i..i + 3].copy_from_slice(&p.rgb);
                    frame[i + 3] = p.alpha;
                    sheet[j..j + 4].copy_from_slice(&frame[i..i + 4]);
                }
                save(&dir.join(format!("{name}-{label}.png")), W, H, &frame);
            }
        }
    }
    if let (Some(dir), Some(sheet)) = (dir, sheet) {
        save(&dir.join("distances.png"), stride, height, &sheet);
    }
}
