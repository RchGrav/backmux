//! Small articulated sprites. All timing, anatomy, lights and habitat
//! preferences are package data. One art character is a projected dot.
use fluitty_scene_api::trajectory::{Feature, Trajectory};

fn sprite(lines: &[&str], palette: &[[u8; 3]], period: f32, start: f32) -> Trajectory {
    let mut points = vec![];
    for (y, row) in lines.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            if c == b' ' {
                continue;
            }
            points.push(Feature {
                xy: [
                    x as f32 - (row.len() / 2) as f32,
                    y as f32 - (lines.len() / 2) as f32,
                ],
                rgb: palette[usize::from(c - b'0')],
                ..Default::default()
            });
        }
    }
    Trajectory {
        period,
        start,
        points,
        ..Default::default()
    }
}

pub fn tracks() -> Vec<Trajectory> {
    let mut jet = sprite(
        &[
            "    0      ",
            "     0     ",
            "0     0    ",
            "00000000001",
            "     0     ",
            "    0      ",
        ],
        &[[167, 183, 206], [255, 249, 210]],
        43.,
        0.,
    );
    jet.recession = 4.;
    jet.height_fraction = 0.14;
    jet.heave = [1.3, 0.45];
    for (y, rgb) in [(-3., [255, 54, 44]), (2., [60, 255, 112]), (0., [255; 3])] {
        jet.points.push(Feature {
            xy: [if y == 0. { 5. } else { -1. }, y],
            rgb,
            separation: 2.,
            pulse_hz: if y == 0. { 1.4 } else { 0. },
            ..Default::default()
        })
    }
    let mut bird = sprite(
        &["0     0", " 00 00 ", "   1   "],
        &[[122, 145, 179], [203, 201, 184]],
        31.,
        18.,
    );
    bird.recession = 2.4;
    bird.height_fraction = 0.24;
    bird.heave = [3., 1.];
    bird.reverse = true;
    for p in &mut bird.points {
        p.oscillation[1] = p.xy[0].abs() * 0.62;
        p.frequency = 7.5;
    }
    let mut tracks = vec![jet, bird];
    for (i, rgb) in [[255, 167, 52], [109, 246, 187], [255, 112, 95]]
        .into_iter()
        .enumerate()
    {
        let mut fish = sprite(
            &["0  000 ", " 000012", "0  000 "],
            &[rgb, [16, 37, 61], [255, 232, 178]],
            14. + i as f32 * 5.,
            4. + i as f32 * 7.,
        );
        fish.reverse = i == 1;
        fish.immersion = Some(3. + 2. * i as f32);
        fish.min_depth = 5. + 2. * i as f32;
        fish.heave = [1., 1.7];
        for p in &mut fish.points {
            if p.xy[0] < -1. {
                p.oscillation[1] = 1.;
                p.frequency = 11.;
            }
        }
        tracks.push(fish);
    }
    let mut octopus = sprite(
        &["  000  ", " 01110 ", " 01010 ", " 20102 ", "  111  "],
        &[[204, 135, 255], [158, 93, 219], [252, 233, 255]],
        38.,
        14.,
    );
    octopus.min_depth = 13.;
    octopus.immersion = Some(5.);
    octopus.heave = [1., 1.1];
    for i in 0..8 {
        for j in 0..4 {
            octopus.points.push(Feature {
                xy: [(i as f32 - 3.5) * (0.65 + 0.24 * j as f32), 3. + j as f32],
                rgb: [184, 105 + 15 * j, 234],
                oscillation: [0.45 * j as f32, 0.4],
                frequency: 3.,
                phase: i as f32 + j as f32 * 0.75,
                ..Default::default()
            });
        }
    }
    tracks.push(octopus);
    let mut duck = sprite(
        &[
            "     00  ",
            "     0122",
            "0    0   ",
            " 00000   ",
            "  333    ",
        ],
        &[
            [248, 235, 191],
            [23, 28, 29],
            [252, 150, 48],
            [201, 155, 104],
        ],
        28.,
        10.,
    );
    duck.immersion = Some(-1.);
    duck.min_depth = 3.;
    duck.reverse = true;
    tracks.push(duck);
    let mut dolphin = sprite(
        &[
            "      0      ",
            "    000000   ",
            "0 00000000122",
            " 00222222    ",
            "0    0       ",
        ],
        &[[91, 164, 212], [26, 51, 80], [175, 228, 249]],
        19.,
        7.,
    );
    dolphin.min_depth = 9.;
    dolphin.immersion = Some(5.);
    dolphin.launch = [18., 2.6, 1.35];
    for p in &mut dolphin.points {
        if p.xy[0] < -2. {
            p.oscillation[1] = 2.;
            p.frequency = 5.;
        }
    }
    tracks.push(dolphin);
    tracks
}
