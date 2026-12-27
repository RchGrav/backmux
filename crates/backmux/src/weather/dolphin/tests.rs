use super::*;
use crate::weather::outlet::Outlet;

const W: usize = 240;
const H: usize = 40;

/// Water from row `top` down, stepped until a dolphin has swum in.
fn visited(top: usize, mask: &[u8]) -> Pool {
    let mut p = Pool::default();
    p.step(W, H, mask);
    p.depth[top * W..].fill(4.);
    p.first = top;
    for _ in 0..6_000 {
        p.step(W, H, mask);
        if p.dolphin.as_ref().is_some_and(|d| d.x > 30. && d.x < 210.) {
            return p;
        }
    }
    panic!("no dolphin came");
}

#[test]
fn a_level_swimmer_shows_the_drawn_pixels_exactly() {
    for (i, pose) in body::DOLPHIN.iter().enumerate() {
        for mirrored in [false, true] {
            let d = Dolphin {
                x: 60.4,
                y: 50.3,
                vx: 0.5,
                phase: (i as f32 + 0.6) / 8.,
                mirrored,
                ..Dolphin::default()
            };
            let mut p = Pool {
                w: W,
                h: H,
                ..Pool::default()
            };
            p.clear_overlay();
            d.draw(&mut p);
            for (y, row) in pose.iter().enumerate() {
                for x in 0..13_usize {
                    let (px, py) = (60 + x - 7, if mirrored { 50 + 4 - y } else { 50 + y - 4 });
                    let bit = super::super::scene::DOT[(py % 4) * 2 + px % 2];
                    let lit = p.fx_dots[py / 4 * (W / 2) + px / 2] & bit != 0;
                    assert_eq!(lit, row >> (12 - x) & 1 == 1, "pose {i} dot {x},{y}");
                }
            }
        }
    }
}

#[test]
fn it_leaps_by_its_own_speed_and_the_pool_keeps_every_drop() {
    let mask = [0; W / 2 * H];
    let mut p = visited(14, &mask);
    let volume = p.volume();
    let (mut leaps, mut highest, mut flying) = (0, 0_f32, false);
    for _ in 0..6_000 {
        p.step(W, H, &mask);
        assert!((p.volume() - volume).abs() < 0.01);
        let line = p.waterline(&mask, p.dolphin.as_ref().unwrap().x);
        let d = p.dolphin.as_ref().unwrap();
        let clear = d.y < line - 8.;
        leaps += i32::from(flying && !clear);
        flying = clear;
        highest = highest.max(line - d.y);
        assert!(
            (-30. ..270.).contains(&d.x) && d.y <= 156.,
            "{} {}",
            d.x,
            d.y
        );
    }
    assert!(
        leaps >= 2 && highest > 12. && highest < 60.,
        "{leaps} leaps, {highest} dots"
    );
}

#[test]
fn it_swims_or_hops_out_of_a_drained_pool_and_never_vanishes() {
    let mask = [0; W / 2 * H];
    let mut p = visited(26, &mask);
    let mut outlet = Outlet {
        left: 56,
        ..Outlet::default()
    };
    let mut last = 0.;
    for _ in 0..30_000 {
        outlet = p.discharge(&mask, outlet);
        p.step(W, H, &mask);
        let Some(d) = &p.dolphin else {
            assert!(!(-10. ..=250.).contains(&last), "gone at {last}");
            return;
        };
        last = d.x;
    }
    panic!("still here at {last}");
}

#[test]
fn a_resize_keeps_it_and_a_shallow_pool_never_calls_one() {
    let mask = [0; W / 2 * H];
    let mut p = visited(14, &mask);
    let depth = 160. - p.dolphin.as_ref().unwrap().y;
    p.step(200, 36, &[0; 100 * 36]);
    let d = p.dolphin.as_ref().expect("lost in a resize");
    assert!((144. - d.y - depth).abs() < 3. && d.x < 200.);

    let mut p = Pool::default();
    p.step(W, H, &mask);
    p.depth[34 * W..].fill(4.);
    p.first = 34;
    for _ in 0..4_000 {
        p.step(W, H, &mask);
        assert!(p.dolphin.is_none());
    }
}

#[test]
fn moving_drain_captures_spins_and_releases_a_swimmer() {
    let mask = [0; W / 2 * H];
    let mut p = visited(14, &mask);
    let mut d = p.dolphin.take().unwrap();
    let mut outlet = Outlet {
        left: 56,
        ..Outlet::default()
    };
    for _ in 0..55 {
        outlet = p.discharge(&mask, outlet);
        p.step(W, H, &mask);
    }
    d.x = 131.;
    d.y = 110.;
    d.vx = 0.7;
    d.vy = 0.;
    let mut rotation = 0.;
    let start = d.x;
    for _ in 0..85 {
        outlet = p.discharge(&mask, outlet);
        assert!(d.step(&mut p, &mask));
        rotation += d.spin;
        p.step(W, H, &mask);
    }
    assert!(d.x < start && rotation > TAU, "x {} spin {rotation}", d.x);
    assert!(d.daze > 0.7);
    let spun = d.spin;
    for _ in 0..12 {
        p.discharge(&mask, Outlet::default());
        assert!(d.step(&mut p, &mask));
        p.step(W, H, &mask);
    }
    assert!(d.spin > 0. && d.spin < spun && d.daze > 0.4);
    for _ in 0..260 {
        assert!(d.step(&mut p, &mask));
        p.step(W, H, &mask);
    }
    assert!(d.spin < 0.01 && d.daze < 0.05);
}
