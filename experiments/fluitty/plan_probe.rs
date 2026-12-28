//! Inspect plan activation without seeding a private particle pool.
use fluitty_host_adapter::HostEngineSession;
use fluitty_scene_api::{ViewProfile, WorldConfig};

fn main() {
    for (name, plan) in [
        ("weather", fluitty_effects::weather_memory_plan()),
        ("living type", fluitty_effects::living_type_plan()),
    ] {
        let mut host = HostEngineSession::new(
            1,
            ViewProfile {
                rows: 70,
                cols: 252,
                ..Default::default()
            },
            WorldConfig::default(),
        )
        .unwrap();
        let result = host.install_plan(plan);
        let deadline = host.next_deadline_ns();
        let ticks: u64 = (0..60).map(|_| host.step_ns(16_666_667)).sum();
        let counts = host.world().telemetry();
        println!(
            "{name}: {result:?}, deadline {deadline:?}, {ticks} ticks, {} active bodies, {} active pages",
            counts.active_bodies, counts.active_pages
        );
    }
}
