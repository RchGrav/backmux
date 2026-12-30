//! Public boundary regressions from the independent RC2 integration audit.
use backmux_weather::{
    demos, destructible_sand_plan, stone_stack, EffectControls, EnvironmentReport, SnowSeverity,
};
use fluitty_core::{
    hydro::{Site, UNIT},
    EngineWorld, SlotSummary, SourceGlyphSeed,
};
use fluitty_scene_api::{
    matter::{Action, MatterScene},
    Command, OpKind, Scene, SceneScope, SimTick,
};
const DT: u64 = 16_000_000;
#[test]
fn external_drain_cannot_spend_foundry_stock() {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(32, 16, &[]);
    let id = w
        .install(demos::tidal_foundry_plan(), SceneScope::TerminalSurface(1))
        .unwrap();
    let nid = w.instances()[&id]
        .compiled
        .nodes
        .values()
        .find(|n| n.op == OpKind::FluidAdvect)
        .unwrap()
        .id;
    for _ in 0..151 {
        w.step_ns(DT);
    }
    assert!(w.ledger().loose > 0);
    let b = w.basin_mut(id, nid).unwrap();
    assert_eq!(b.stored(0).0, 0);
    b.configure(
        0,
        Site {
            wall: true,
            outlet: true,
            ..Default::default()
        },
    );
    b.pour(0, UNIT);
    w.step_ns(DT);
    let b = w.instances()[&id].basin(nid).unwrap();
    assert_eq!(b.drained, UNIT);
    assert_eq!(w.ledger().exported, 0);
    assert_eq!(b.total() - b.drained, w.ledger().loose * UNIT);
}

#[test]
fn one_material_thaws_without_counting_or_spending_the_other() {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(100, 30, &[]);
    w.execute(stone_stack(200.));
    assert_eq!((w.snowball_count(), w.snowman_count()), (0, 0));
    assert_eq!(w.environment_stock().snowball_mass, 0.);
    w.spawn_snowman(0.7);
    assert_eq!((w.snowball_count(), w.snowman_count()), (3, 1));
    w.apply_environment_report(&EnvironmentReport {
        ambient_c: 10.,
        ..Default::default()
    });
    for _ in 0..9000 {
        if w.next_deadline_ns().is_none() {
            break;
        }
        w.step_ns(DT);
    }
    assert_eq!(w.next_deadline_ns(), None);
    assert_eq!(w.ledger().held_in_entities, 6400);
    assert_eq!(w.ledger().loose, 0);
    assert_eq!(w.ledger().vapor, 4770);
    assert_eq!(w.material_state().film.as_ref().unwrap().vapor, 4770 * UNIT);
    assert!(w.ledger().verify_closure());
}

#[test]
fn burst_moves_held_stock_to_bed_then_vapor() {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(40, 12, &[]);
    w.execute(stone_stack(60.));
    w.apply_environment_report(&EnvironmentReport::default());
    w.throw_snowball(30., 10., 0., 80., 100.);
    for _ in 0..5 {
        w.step_ns(DT);
    }
    assert_eq!(w.snowball_count(), 0);
    assert_eq!(w.ledger().held_in_entities, 6400);
    assert_eq!(w.ledger().loose, 100);
    assert!((w.stock().mass - 100.).abs() < 0.01);
    w.apply_environment_report(&EnvironmentReport {
        ambient_c: 10.,
        ..Default::default()
    });
    for _ in 0..1500 {
        if w.next_deadline_ns().is_none() {
            break;
        }
        w.step_ns(DT);
    }
    assert_eq!(w.ledger().vapor, 100);
    assert_eq!(w.ledger().held_in_entities, 6400);
    assert_eq!(w.ledger().loose, 0);
}

#[test]
fn resize_preserves_stock_and_accepts_its_own_checkpoint() {
    let mut w = EngineWorld::new(Default::default());
    w.sync_source_glyphs(10, 6, &[]);
    let r = EnvironmentReport {
        ambient_c: -2.,
        snow_severity: SnowSeverity::Blizzard,
        precip_rate_scale: 1.,
        ..Default::default()
    };
    w.apply_environment_report(&r);
    for _ in 0..100 {
        w.step_ns(DT);
    }
    w.execute(stone_stack(60.));
    let mass = w.stock().mass;
    assert!(mass > 0.);
    for (cols, rows) in [(20, 12), (4, 5)] {
        let g = SourceGlyphSeed::from_char(1, 1, rows - 1, cols - 1, 'A', [0; 3], true);
        w.sync_source_glyphs(cols, rows, &[g]);
        w.apply_environment_report(&r);
        assert!((w.stock().mass - mass).abs() < 0.01);
        assert_eq!(w.stock().body_mass, 6400.);
        let state = w.material_state();
        assert_eq!(
            state.film.as_ref().unwrap().dimensions(),
            (cols as usize, rows as usize)
        );
        assert_eq!(state.bed.as_ref().unwrap().cols, cols as usize * 8);
        let mut fresh = EngineWorld::new(Default::default());
        fresh.sync_source_glyphs(cols, rows, &[g]);
        assert_eq!(fresh.execute(Action::Restore(w.snapshot().unwrap())), 1);
        assert_eq!(fresh.stock().mass, w.stock().mass);
        assert_eq!(fresh.ledger(), w.ledger());
        fresh.step_ns(DT);
    }
}

#[test]
fn cancelled_mesh_is_reclaimed_and_survivor_tracks_solved_corners() {
    let mut w = EngineWorld::new(Default::default());
    let first = w
        .install(destructible_sand_plan(), SceneScope::TerminalSurface(1))
        .unwrap();
    let id = w
        .install(
            demos::destructible_sand_plan(),
            SceneScope::TerminalSurface(2),
        )
        .unwrap();
    let nid = w.instances()[&id]
        .compiled
        .nodes
        .values()
        .find(|n| n.op == OpKind::FractureTemplate)
        .unwrap()
        .id;
    w.step_ns(DT);
    assert_eq!(w.meshes().len(), 2);
    w.transact(SimTick(1), &[Command::Cancel(first)]).unwrap();
    assert_eq!(w.meshes().len(), 1);
    assert!(w
        .inspect_plan(id)
        .unwrap()
        .last_outputs
        .values()
        .any(|v| matches!(
            v,
            SlotSummary::MeshRef {
                mesh_index: Some(0),
                ..
            }
        )));
    let mut last = None;
    for tick in 2..=28 {
        w.step_ns(DT);
        if [10, 20, 28].contains(&tick) {
            let p = w.instances()[&id].fracture(nid).unwrap();
            assert_ne!(last, Some(p.shards[0].center));
            last = Some(p.shards[0].center);
            for (f, corners) in p
                .shards
                .iter()
                .chain(&p.grains)
                .zip(w.meshes()[0].positions.as_chunks::<4>().0)
            {
                assert_eq!(
                    f.center,
                    [
                        corners.iter().map(|v| v.x).sum::<f32>() / 4.,
                        corners.iter().map(|v| v.y).sum::<f32>() / 4.
                    ]
                );
            }
        }
    }
    w.transact(SimTick(28), &[Command::Cancel(id)]).unwrap();
    assert!(w.meshes().is_empty());
    assert_eq!(w.next_deadline_ns(), None);
    assert_eq!(w.step_ns(DT), 0);
}

#[test]
fn rolling_body_transforms_its_public_art() {
    use fluitty_scene_api::matter::{Mark, Part};
    let mut w = EngineWorld::new(Default::default());
    let color = [1, 2, 3];
    let id = w.execute(Action::Assemble {
        material: 7,
        at: [100., 0.],
        speed: [100., 0.],
        parts: vec![Part {
            radius: Some(16.),
            mass: 500.,
            color: [255; 3],
            art: vec![Mark {
                dx: 4,
                dy: 0,
                color,
                alpha: 255,
            }],
        }],
    });
    for _ in 0..7 {
        w.step_ns(DT);
    }
    let b = w.material_state().bodies.get(id).unwrap();
    let mut samples = vec![];
    w.collect_active_samples(None, &mut samples);
    let mark = samples.iter().find(|p| p.rgb == color).unwrap();
    let dx = mark.x_px as i32 - (b.pos[0] / 4.).round() as i32;
    let dy = mark.y_px as i32 - (24 * 4 - (b.pos[1] / 4.).round() as i32);
    assert_ne!(dy, 0);
    assert_eq!(
        (dx, dy),
        (
            (4. * b.angle.cos()).round() as i32,
            (4. * b.angle.sin()).round() as i32
        )
    );
}

#[test]
fn viewport_alone_moves_the_configured_outlet() {
    for open in [false, true] {
        let mut w = EngineWorld::new(Default::default());
        w.sync_source_glyphs(10, 6, &[]);
        w.apply_environment_report(&EnvironmentReport {
            drain_open: open,
            snow_severity: SnowSeverity::Blizzard,
            precip_rate_scale: 1.,
            ..Default::default()
        });
        for (cols, rows) in [(10, 6), (20, 12), (4, 5)] {
            w.set_viewport(cols, rows);
            let size = usize::from(cols) * usize::from(rows);
            for steps in [0, 100] {
                for _ in 0..steps {
                    w.step_ns(DT);
                }
                let film = w.material_state().film.as_ref().unwrap();
                assert_eq!(film.dimensions(), (usize::from(cols), usize::from(rows)));
                assert_eq!(w.environment_report().drain_open, open);
                let outlets: Vec<_> = (0..size).filter(|&i| film.site(i).outlet).collect();
                assert_eq!(
                    outlets,
                    open.then_some(size - 1).into_iter().collect::<Vec<_>>()
                );
            }
        }
    }
}

#[test]
fn contact_islands_dispatch_on_the_world_scheduler() {
    let mut w = EngineWorld::new(Default::default());
    w.set_worker_threads(4);
    for col in 1..=10 {
        w.throw_snowball(6. * col as f32, 4., 0., 0., 100.);
    }
    w.scheduler().reset_telemetry();
    w.step_ns(DT);
    let t = w.scheduler().telemetry();
    if w.scheduler().effective_workers() > 1 {
        assert!(t.scheduled_jobs > 0);
    } else {
        assert!(t.inline_bypasses > 0);
    }
}
