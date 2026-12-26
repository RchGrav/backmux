use backmux_engine::{*, effects::Effect, compositor::VisualOverlay};

fn mouse(s: &mut SnowSceneEffect, code: u8, suffix: char, x: usize, t: u64) {
    let bytes = format!("\x1b[<{code};{x};10{suffix}");
    let mut parser = SgrMouseParser::new();
    let (events, keys) = parser.feed(bytes.as_bytes());
    assert_eq!(events.len(), 1);
    assert!(keys.is_empty());
    s.handle_sgr_mouse(events[0], 120, 40, t, 60, 10);
}

fn tick(s: &mut SnowSceneEffect, world: &mut SimWorld, t: u64) {
    s.tick(&mut EffectAuthoringContext {
        world,
        now_ms: t,
        dt_s: 0.016,
        pointer_px: None,
        last_key: None,
        reported_damage: vec![],
    });
}

#[test]
fn secondary_only_and_entry_without_sweep() {
    let mut s = SnowSceneEffect::new(120, 40, 42);
    s.prewarm_seconds(45.0);
    s.drift.depth.fill(12.0);
    for b in [0, 1, 64, 130] {
        mouse(&mut s, b, 'M', 31, 12);
        assert!(s.hand.balls.held.is_none());
    }
    mouse(&mut s, 2, 'M', 31, 16);
    assert_eq!(s.hand.hand.x, 244.0);
    assert_eq!(s.hand.hand.z, 8.0);
    assert!(s.piles.on_box.cut_to.iter().all(|v| v.is_infinite()));
    let held = s.hand.balls.held.unwrap();
    mouse(&mut s, 34, 'M', 34, 22);
    mouse(&mut s, 0, 'm', 34, 23);
    assert_eq!(s.hand.balls.held, Some(held));
    mouse(&mut s, 2, 'm', 34, 26);
    assert!(s.hand.balls.held.is_none());
    mouse(&mut s, 34, 'M', 31, 30);
    assert!(s.hand.balls.held.is_none());
}

#[test]
fn swept_excavation_and_delayed_surface() {
    let mut s = SnowSceneEffect::new(120, 40, 42);
    s.prewarm_seconds(599.0);
    assert!(s.piles.ground.depth.iter().all(|&d| d == 0.0));
    s.prewarm_seconds(3000.0);
    let mut world = SimWorld::new(120, 40, 42);
    let mut surf = PixelSurface::new(120, 40);
    let vt = VtGrid::new(10, 60);
    s.clear_airborne_for_test();
    s.rasterize(&mut surf, &mut VisualOverlay::default(), &vt);
    let i = (2..480)
        .step_by(4)
        .max_by(|&a, &b| {
            (s.piles.ground.depth[a] - s.piles.on_box.depth[a])
                .total_cmp(&(s.piles.ground.depth[b] - s.piles.on_box.depth[b]))
        })
        .unwrap();
    let h = s.piles.ground.depth[i];
    assert!(h > s.piles.on_box.depth[i]);
    assert_eq!(surf.get(i / 4, 40usize.saturating_sub((h / 4.0).ceil() as usize)).1, 255);
    mouse(&mut s, 35, 'M', 1, 10);
    mouse(&mut s, 35, 'M', 60, 42);
    assert!(s.piles.ground.cut_to[i].is_finite());
    assert!(s.piles.hand.vx > 0.0);
    tick(&mut s, &mut world, 48);
    assert!(s.piles.ground.depth[i] < h);
    assert!(!s.piles.grains.is_empty());
}

#[test]
fn report_end_drains_airborne_only() {
    let mut s = SnowSceneEffect::new(120, 40, 42);
    s.prewarm_seconds(45.0);
    let mut w = SimWorld::new(120, 40, 42);
    let initial = s.airborne_flakes();
    s.apply_report(Some(SnowSeverity::Heavy), -0.25);
    assert!(s.airborne_flakes() > initial);
    let count = s.airborne_flakes();
    let pile = s.piles.on_box.depth.clone();
    s.apply_report(None, 0.0);
    assert_eq!(s.airborne_flakes(), count);
    for t in 1..=800 {
        tick(&mut s, &mut w, t * 16);
    }
    assert_eq!(s.airborne_flakes(), 0);
    assert_eq!(s.piles.on_box.depth, pile);
}

#[test]
fn bank_contour_matches_fresh_raster() {
    let mut s = SnowSceneEffect::new(120, 40, 42);
    s.prewarm_seconds(45.0);
    s.clear_airborne_for_test();
    let mut surf = PixelSurface::new(120, 40);
    let vt = VtGrid::new(10, 60);
    let mut ov = VisualOverlay::default();
    for height in [20.0, 40.0, 4.0, 0.0] {
        s.drift.depth.fill(height);
        s.rasterize(&mut surf, &mut ov, &vt);
        let mut fresh = SnowSceneEffect::new(120, 40, 42);
        fresh.prewarm_seconds(45.0);
        fresh.clear_airborne_for_test();
        fresh.drift.depth.fill(height);
        let mut expected = PixelSurface::new(120, 40);
        fresh.rasterize(&mut expected, &mut ov, &vt);
        for y in 0..40 {
            for x in 0..120 {
                assert_eq!(surf.get(x, y), expected.get(x, y));
            }
        }
    }
}

#[test]
fn shift_clips_and_propagates_edits() {
    let mut v = VtGrid::new(1, 6);
    for ch in "ABCDEF".chars() {
        v.put_char(ch);
    }
    let mut c = Compositor::new(1, 6);
    let s = PixelSurface::new(12, 4);
    let mut d = EffectDeclaration::background_only();
    d.can_visual_text_displacement = true;
    let cfg = EffectConfig {
        allow_visual_text_displacement: true,
        ..Default::default()
    };
    let mut draw = |v: &VtGrid, shift, full| {
        let mut ov = VisualOverlay::default();
        ov.row_shift.push((0, shift));
        c.compose(
            v,
            &s,
            &BrailleAdapter,
            d,
            cfg,
            UserRestrictions::from_preset(DisruptionPreset::VisualEffects),
            Some(&ov),
            full,
        )
        .iter()
        .map(|c| c.ch)
        .collect::<String>()
    };
    assert_eq!(draw(&v, 1, false), " ABCDE");
    v.clear_dirty();
    v.set(0, 2, GroundTruthCell { ch: 'X', ..Default::default() });
    assert_eq!(draw(&v, 1, false), " ABXDE");
    assert_eq!(draw(&v, 1, true), " ABXDE");
    assert_eq!(draw(&v, -1, false), "BXDEF ");
    assert_eq!(draw(&v, i32::MIN, false), "      ");
    assert_eq!(v.plain_text(), "ABXDEF");
}

#[test]
fn wide_continuation_and_combining_survive_effect_and_scroll() {
    let mut v = VtGrid::new(2, 6);
    v.cursor_row = 1;
    for ch in "雪e\u{301}Z".chars() {
        v.put_char(ch);
    }
    v.scroll_up_region(0, 1);
    let mut s = PixelSurface::new(12, 8);
    s.set(2, 0, Rgb::WHITE, 255);
    let mut c = Compositor::new(2, 6);
    let f = c.compose(
        &v,
        &s,
        &BrailleAdapter,
        EffectDeclaration::background_only(),
        Default::default(),
        Default::default(),
        None,
        false,
    );
    assert_eq!(f[1].width, 0);
    assert!(AnsiEmitter::new(2, 6).emit(f, None).0.contains("雪e\u{301}Z"));
    v.cursor_row = 0;
    v.cursor_col = 1;
    v.erase_in_line(0);
    assert!(v.plain_text().trim().is_empty());
    assert_eq!(v.get(0, 0).unwrap().width, 1);
}
