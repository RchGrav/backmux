use super::*;

#[test]
fn outlet_drains_pooled_water_and_retains_rain_and_intensity() {
    let (mut scene, _) = fixture();
    let mut input = request();
    input.snow = false;
    input.rain = 0.8;
    input.celsius = 3.;
    input.percent = 200;
    input.drainage = 2;
    scene.advance(&input).unwrap();

    for tick in 1..=240 {
        input.now = tick * 16;
        scene.advance(&input).unwrap();
    }
    let drained = |s: &Scene| {
        s.engine
            .world()
            .material_state()
            .film
            .as_ref()
            .unwrap()
            .drained
    };
    assert!(scene.engine.environment_stock().surface_water_volume > 0.);
    assert_eq!(drained(&scene), 0);
    input.drain_open = true;
    for tick in 241..=340 {
        input.now = tick * 16;
        scene.advance(&input).unwrap();
        input.drain_open = false;
    }
    assert!(drained(&scene) > 0);
    let report = scene.engine.environment_report();
    assert_eq!(
        (report.water_flow, report.drainage, report.inhabitants),
        (0, 2, true)
    );
    assert_eq!(scene.engine.environment_report(), input.report());
    assert!(scene.engine.environment_stock().airborne_raindrops > 0);
}

#[test]
fn changed_settings_replay_without_repeated_events_or_new_checkpoints() {
    use behavior_sidecar::{decode_sidecar_chunks, SidecarRecord};
    let (mut scene, raw) = fixture();
    let mut q = request();
    for tick in 0..=105 {
        q.now = tick * 16;
        scene.advance(&q).unwrap();
    }
    scene.attach_behavior_sidecar(None, 228, 1, 1).unwrap();
    let mut records = Vec::new();
    let mut cuts = Vec::new();
    let mut options = Vec::new();
    for tick in 1..=12 {
        if tick == 1 {
            q.water_flow = 1;
            q.drainage = 1;
            q.inhabitants = false;
        } else if tick == 4 {
            q.water_flow = 2;
            q.drainage = 2;
        } else if tick == 8 {
            q.water_flow = 0;
            q.drainage = 3;
            q.inhabitants = true;
        }
        q.now += 16;
        scene.advance(&q).unwrap();
        if matches!(tick, 3 | 6 | 12) {
            cuts.push((
                scene.engine.world().sim_time_ns(),
                scene.engine.simulation_digest(),
            ));
        }
        while let Some(packet) = scene.drain_behavior_packet() {
            records.extend(decode_sidecar_chunks(&packet.body).unwrap());
        }
    }
    for rec in &records {
        if let SidecarRecord::ActiveInput { payload_json, .. } = &rec.record {
            let data = serde_json::from_str::<serde_json::Value>(payload_json).unwrap();
            let r = &data["EnvironmentValue"]["report"];
            options.push((
                r["water_flow"].as_u64().unwrap(),
                r["drainage"].as_u64().unwrap(),
                r["inhabitants"].as_bool().unwrap(),
                r["drain_open"].as_bool().unwrap(),
            ));
        }
    }
    assert_eq!(
        options,
        [
            (1, 1, false, false),
            (2, 2, false, false),
            (0, 3, true, true)
        ]
    );
    assert_eq!(
        records
            .iter()
            .filter(|r| matches!(r.record, SidecarRecord::Checkpoint { .. }))
            .count(),
        1
    );
    let mut player = replay::BehaviorPlayer::open_range(records, None).unwrap();
    for (ns, digest) in cuts.iter().chain(cuts.iter().rev()) {
        player.seek(*ns).unwrap();
        assert_eq!(
            &player.render(&mut raw.clone(), 12, 40, marks).unwrap(),
            digest
        );
    }
}

#[test]
fn inhabitants_wake_a_settled_world_and_keep_flying_in_clear_weather() {
    let (mut sink, mut q, _) = settled_front();
    let scene = sink.scene.as_mut().unwrap();
    q.inhabitants = true;
    q.now += 16;
    scene.advance(&q).unwrap();
    let gull = |s: &Scene| s.engine.world().agent_states(2).unwrap()[0].pos;
    let before = gull(scene);
    assert!(scene.due.is_some());
    q.now += 32;
    scene.advance(&q).unwrap();
    assert_ne!(before, gull(scene));
    assert!(scene.due.is_some());
}
