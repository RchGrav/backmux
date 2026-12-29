use super::{DrainMode, Outlet, Pool};

#[test]
fn overflow_auto_drain_starts_above_button_and_follows_drag() {
    let (w, h) = (160, 24);
    let solid = vec![0; w * h / 2];
    let mut p = Pool::default();
    p.drain_mode = DrainMode::Overflow;
    p.step(w, h, &solid);
    // Keep water deeper on the left (cols 0..20) than at button col 52 so a
    // deepest-column fallback would pick the wrong side.
    for x in 0..w {
        p.add(h - 1, x, if x < 40 { 22. } else { 12. });
    }
    p.step(w, h, &solid);
    let mut d = p.discharge_around(&solid, Outlet::default(), false, 52, &[]);
    assert_eq!(d.left, 0);
    assert_eq!(d.opening, 0.);

    // Push peak depth above the 28% overflow threshold while keeping cols 0..20 deepest.
    for x in 0..w {
        p.add(h - 1, x, if x < 40 { 66. } else { 62. });
    }
    p.step(w, h, &solid);
    d = p.discharge_around(&solid, d, false, 52, &[]);
    assert_eq!(d.left, 52);
    assert_eq!(p.active_drains[0].left_col, 52);

    for _ in 0..60 {
        d = p.discharge_around(&solid, d, false, 52, &[]);
        p.step(w, h, &solid);
    }
    let spin = p.vortex.circulation;
    assert_eq!(p.vortex.axis(), 2 * 52 + 7);
    assert!(
        spin > 2.,
        "expected developed whirlpool, got circulation {spin}"
    );

    // Slide the open auto-drain toward dragged button col 24, one col per 2 steps.
    for tick in 0..60 {
        if d.left > 24 && tick % 2 == 0 {
            d.left -= 1;
        }
        d = p.discharge_around(&solid, d, false, 24, &[]);
        p.step(w, h, &solid);
        assert!(
            p.vortex.circulation > 0.9 * spin,
            "lost spin during auto-drain drag at tick {tick}: {}",
            p.vortex.circulation
        );
    }
    assert_eq!(d.left, 24);
    assert_eq!(p.vortex.axis(), 2 * 24 + 7);
}

#[test]
fn open_auto_drain_starts_above_button() {
    let (w, h) = (160, 24);
    let solid = vec![0; w * h / 2];
    let mut p = Pool::default();
    p.drain_mode = DrainMode::Open;
    p.step(w, h, &solid);
    for x in 0..w {
        p.add(h - 1, x, if x < 40 { 48. } else { 4. });
    }
    p.step(w, h, &solid);
    let d = p.discharge_around(&solid, Outlet::default(), false, 48, &[]);
    assert_eq!(d.left, 48);
    assert_eq!(p.active_drains[0].left_col, 48);
}

#[test]
fn wide_pool_drain_time_and_budget() {
    let (w, h) = (504, 70);
    let solid = vec![0; w * h / 2];
    let mut p = Pool::default();
    p.step(w, h, &solid);
    p.depth[w * 35..].fill(4.);
    p.first = 35;
    let mut d = Outlet {
        left: 122,
        ..Default::default()
    };
    let initial = p.volume();
    let mut removed = 0.;
    for tick in 1..=1500 {
        d = p.discharge(&solid, d);
        removed += d.flow as f64;
        p.step(w, h, &solid);
        if tick == 600 || tick == 1500 || !p.has_water() {
            eprintln!("tick {tick} volume {} deducted {removed}", p.volume());
            assert!((initial - p.volume() - removed).abs() < 0.3);
        }
        if !p.has_water() {
            return;
        }
    }
    panic!("water still present after 24 simulation seconds");
}
