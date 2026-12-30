use super::*;
use backmux::behavior_index;
use behavior_sidecar::DECODED;
use std::fs::File;
use std::io::Write;

#[test]
fn fixed_cut_decodes_only_the_selected_engine_chunks_after_future_appends() {
    const CUT: u64 = 4_192_000_000;
    let (mut scene, _) = make_scene(false);
    let mut input = base_input(0);
    input.severity = 3;
    for t in (0..=4192).step_by(16) {
        input.now = t;
        scene.advance(&input).unwrap();
    }
    scene.attach_behavior_sidecar(None, 42, 1, 1).unwrap();
    let expected = scene.engine.simulation_digest().to_hex();
    let mut prefix = Vec::new();
    while let Some(packet) = scene.drain_behavior_packet() {
        prefix.extend(packet.body);
    }
    let mut future = Vec::new();
    let mut first = 0;
    for n in 1..=20 {
        input.now += 16;
        scene.advance(&input).unwrap();
        scene.record_behavior_checkpoint(false).unwrap();
        while let Some(packet) = scene.drain_behavior_packet() {
            future.extend(packet.body);
        }
        if n == 1 {
            first = future.len();
        }
    }
    assert!(future.len() >= first * 8);
    let render = |file: &mut File, ns| {
        let meta = file.metadata().unwrap();
        let (header, span, seq) =
            behavior_index::ranges(file, &meta, meta.len(), ns, Some((42, 1))).unwrap();
        DECODED.set((0, 0));
        let frame = crate::fluitty::render_archive(
            &mut backmux::web::TrackReader::new(file),
            header,
            span,
            backmux::web::Projection::Frame(ns),
            seq,
        )
        .unwrap();
        let data: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(data["target_ns"], ns.to_string());
        if ns == CUT {
            assert_eq!(data["digest"], expected);
        }
        DECODED.get()
    };
    for size in [first, future.len()] {
        let path = std::env::temp_dir().join(format!("bm-behavior-{}-{size}", std::process::id()));
        let mut file = File::options()
            .create_new(true)
            .read(true)
            .append(true)
            .open(&path)
            .unwrap();
        std::fs::remove_file(path).unwrap();
        file.write_all(&prefix).unwrap();
        file.write_all(&future[..size]).unwrap();
        let cold = render(&mut file, CUT);
        assert_eq!(cold, (prefix.len(), 2));
        assert_eq!(render(&mut file, CUT), (0, 0));
        file.write_all(&future[size..]).unwrap();
        assert_eq!(render(&mut file, CUT), (0, 0));
        eprintln!(
            "4192 ms, {} archive bytes, cold decode {cold:?}, repeat (0, 0)",
            prefix.len() + size
        );
        assert_eq!(render(&mut file, CUT + 16_000_000).1, 2);
        assert_eq!(render(&mut file, CUT), cold);
    }
}

#[test]
fn host_progress_extension_is_optional_for_the_pinned_engine() {
    use behavior_sidecar::SidecarRecord;
    let progress = SidecarRecord::Progress {
        simulation_digest: Some("a1".repeat(32)),
        last_contiguous_seq: 7,
        committed_ns: 192_000_000,
        required_sources: vec![],
    };
    let raw = progress.to_json_bytes().unwrap();
    assert_eq!(SidecarRecord::from_json_bytes(&raw).unwrap(), progress);
    let engine: fluitty_scene_api::BehaviorRecord = serde_json::from_slice(&raw).unwrap();
    let stripped = serde_json::to_vec(&engine).unwrap();
    assert_eq!(
        SidecarRecord::from_json_bytes(&stripped).unwrap(),
        SidecarRecord::Progress {
            simulation_digest: None,
            last_contiguous_seq: 7,
            committed_ns: 192_000_000,
            required_sources: vec![],
        }
    );
}
