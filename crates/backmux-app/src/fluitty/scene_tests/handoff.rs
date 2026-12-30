use super::*;

#[test]
fn living_type_spends_only_elapsed_time() {
    let (mut scene, _) = fixture();
    let mut input = request();
    input.snow = false;
    input.living = true;
    scene.advance(&input).unwrap();
    input.living = false;
    for ms in 0..=700 {
        input.now = ms;
        scene.advance(&input).unwrap();
        if scene.engine.all_active_leases().is_empty() {
            eprintln!("Living Type handoff at {ms} ms");
            assert!((590..=640).contains(&ms));
            return;
        }
    }
    panic!("Living Type lease still active after 700 ms");
}
