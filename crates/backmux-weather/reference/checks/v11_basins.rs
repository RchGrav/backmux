use crate::EnvironmentSim;
use backmux_weather::{EnvironmentCheckpoint, EnvironmentReport};
use fluitty_core::layer::Layer;
use fluitty_scene_api::PlayableBounds;

fn scene() -> EnvironmentSim {
    let mut sim = EnvironmentSim::new(4, 8, PlayableBounds::for_viewport(4, 8), 176);
    sim.apply_report(&EnvironmentReport {
        ambient_c: 2.,
        sunlight_override: Some(0.),
        ..Default::default()
    });
    sim
}

#[test]
fn simultaneous_proposals_use_head_and_cannot_overdraw_a_donor() {
    let mut layer = Layer::new(3);
    assert!(layer.set_elevation(1, 2.));
    for i in 0..2 {
        assert!(layer.set_conductance(i, 0.5));
    }
    let mut depth = [1., 1., 1.];
    layer.advance(&mut depth, 0.25, true);
    assert_eq!(depth, [1.25, 0.5, 1.25]);
    layer.advance(&mut depth, 100., true);
    assert_eq!(depth, [1.5, 0., 1.5]);
    assert!(!layer.active(&depth, true));
    assert_eq!(layer.discharged, 0.);
}

#[test]
fn only_explicit_connected_outlet_drains_then_breach_propagates() {
    let mut sim = scene();
    let h = &mut sim.hydro;
    h.water_depth.fill(1.);
    assert!(h.layer.set_conductance(3, 0.));
    h.layer.advance(&mut h.water_depth, 0.1, true);
    assert_eq!(h.water_depth, [1.; 8]);
    assert!(h.layer.set_outlet(0, 2.));
    h.layer.advance(&mut h.water_depth, 0.1, false);
    assert_eq!(h.water_depth, [1.; 8]);
    sim.report.drain_open = true;
    for _ in 0..300 {
        sim.step_16ms(0.016);
    }
    let h = &mut sim.hydro;
    assert_eq!(&h.water_depth[4..], &[1.; 4]);
    assert!(h.layer.discharged > 2.);
    assert!((h.surface_water_total() + h.layer.discharged - 8.).abs() < 1e-5);
    assert_eq!(h.total_infiltrated, 0.);
    assert_eq!(h.total_evaporated, 0.);
    h.layer.set_conductance(3, 1.);
    sim.step_16ms(0.016);
    assert!(sim.hydro.water_depth[4] < 1.);
    assert_eq!(sim.hydro.water_depth[5], 1.);
}

fn snapshot(s: &EnvironmentSim) -> EnvironmentCheckpoint {
    serde_json::from_str(&serde_json::to_string(&s.checkpoint()).unwrap()).unwrap()
}

#[test]
fn frozen_drip_releases_once_and_replays_local_stock() {
    let mut sim = scene();
    sim.report.ambient_c = -2.;
    let mut mask = [0; 32];
    mask[9] = 1;
    sim.sync_occupancy(&mask);
    sim.snow.ledges.deposit_glaze(2, 1.);
    sim.hydro.water_depth[5] = 2.;
    sim.hydro.layer.set_conductance(4, 0.);
    sim.hydro.layer.set_outlet(7, 0.5);
    let before = snapshot(&sim);
    for _ in 0..2 {
        sim.sync_occupancy(&[0; 32]);
        sim.sync_occupancy(&[0; 32]);
        assert_eq!(sim.hydro.falling_ice.len(), 1);
        assert_eq!(sim.snow.ledges.total_glaze(), 0.);
        sim.step_16ms(0.016);
        let midway = snapshot(&sim);
        let mut replay = scene();
        replay.restore(&midway);
        assert_eq!(replay.hydro.falling_ice.len(), 1);
        assert_eq!(sim.hydro.water_depth, replay.hydro.water_depth);
        for _ in 0..90 {
            sim.step_16ms(0.016);
            replay.step_16ms(0.016);
        }
        assert!(replay.hydro.falling_ice.is_empty());
        assert_eq!(replay.hydro.glaze_ground[2], 1.25);
        assert_eq!(sim.hydro.glaze_ground, replay.hydro.glaze_ground);
        assert_eq!(sim.hydro.water_depth, replay.hydro.water_depth);
        sim.restore(&before);
    }
}

#[test]
fn evaporation_is_independent_of_drainage() {
    let mut sim = scene();
    sim.report.sunlight_override = Some(1.);
    sim.report.drain_open = true;
    sim.hydro.water_depth.fill(1.);
    sim.step_16ms(0.016);
    assert!(sim.hydro.total_evaporated > 0.);
    assert_eq!(sim.hydro.layer.discharged, 0.);
    assert_eq!(sim.hydro.total_infiltrated, 0.);
    assert_eq!(sim.stock_snapshot().infiltrated_or_drained_volume, 0.);
}

#[test]
fn precipitation_feeds_two_basins_and_one_live_ledge() {
    use crate::env_sim::hydro_storm::RainDrop;
    let mut sim = scene();
    let mut mask = [0; 32];
    mask[9] = 1;
    sim.sync_occupancy(&mask);
    sim.report.rain_flux = 0.3;
    sim.hydro.layer.set_conductance(3, 0.);
    sim.hydro.layer.set_outlet(0, 1.);
    for (x, y, freezing) in [(0.5, 31.4, false), (6.5, 31.4, false), (2.5, 7.9, true)] {
        sim.hydro.drops.push(RainDrop {
            x,
            y,
            vx: 0.,
            vy: 1.,
            terminal: 1.,
            layer: 2,
            freezing,
        });
    }
    sim.step_16ms(0.016);
    assert!(sim.hydro.drops.is_empty());
    let initial = sim.snow.ledges.total_glaze();
    assert!(initial > 0.);
    let cp = snapshot(&sim);
    for _ in 0..2 {
        sim.report.rain_flux = 0.;
        sim.report.drain_open = true;
        sim.sync_occupancy(&[0; 32]);
        assert_eq!(sim.hydro.falling_ice.len(), 1);
        assert_eq!(sim.hydro.falling_ice[0].mass as f64, initial);
        for _ in 0..100 {
            sim.step_16ms(0.016);
        }
        assert!(sim.hydro.layer.discharged > 0.25);
        assert!((sim.hydro.water_depth[4..].iter().sum::<f32>() - 0.35).abs() < 1e-5);
        sim.restore(&cp);
    }
}

#[test]
fn resize_in_flight_preserves_local_checkpoint_through_landing() {
    for x in [6, 2] {
        let mut live = scene();
        live.report.ambient_c = -2.;
        let mut mask = [0; 32];
        mask[8 + x / 2] = 1;
        live.sync_occupancy(&mask);
        live.snow.ledges.deposit_glaze(x, 1.);
        live.sync_occupancy(&[0; 32]);
        let bounds = PlayableBounds::for_viewport(2, 8);
        live.resize_or_rebound(2, 8, bounds);
        live.sync_occupancy(&[0; 16]);
        live.hydro.water_depth[1] = 2.;
        let mut replay = EnvironmentSim::new(2, 8, bounds, 176);
        replay.restore(&snapshot(&live));
        assert_eq!(replay.hydro.water_depth, [0., 2., 0., 0.]);
        assert_eq!(replay.hydro.falling_ice.len(), 1);
        let site = x.min(3);
        assert_eq!(replay.hydro.falling_ice[0].x, site);
        assert_eq!(replay.hydro.falling_ice[0].mass, 1.25);
        for _ in 0..90 {
            live.step_16ms(0.016);
            replay.step_16ms(0.016);
            assert_eq!(replay.hydro.water_depth, live.hydro.water_depth);
            assert_eq!(replay.hydro.glaze_ground, live.hydro.glaze_ground);
        }
        assert!(replay.hydro.falling_ice.is_empty());
        assert!(replay.hydro.glaze_ground[site] >= 1.25);
    }
}
