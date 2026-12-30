use crate::EngineWorld;
use backmux_weather::{environmental_world_plan, weather_memory_plan};
use fluitty_scene_api::{Scene, SceneScope};

#[test]
fn labels_neither_select_a_runtime_nor_duplicate_emission() {
    let mut a = EngineWorld::new(Default::default());
    let mut b = EngineWorld::new(Default::default());
    let mut renamed = weather_memory_plan();
    renamed.name = "environmental-world".into();
    for node in &mut renamed.nodes {
        node.label = format!("node-{}", node.id.0);
    }
    a.install(weather_memory_plan(), SceneScope::PersistentWorld(1))
        .unwrap();
    b.install(renamed, SceneScope::PersistentWorld(1)).unwrap();
    assert!(!b.env_sim().enabled);
    for _ in 0..10 {
        a.step_ns(16_000_000);
        b.step_ns(16_000_000);
    }
    assert_eq!(a.pool().total_particles(), 28);
    assert_eq!(a.state_hash(), b.state_hash());
    let mut e = environmental_world_plan();
    e.name = "unrelated".into();
    let mut world = EngineWorld::new(Default::default());
    world.install(e, SceneScope::PersistentWorld(2)).unwrap();
    assert!(world.env_sim().enabled);
}
