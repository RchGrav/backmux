//! T2 (#189) Backmux Pinot5 isolation, text search/copy invariance, and graceful missing/
//! incompatible behavioral sidecar playback tests (`TIMING.md` §T2).
use super::*;
use backmux::th::pinot::chunks::{read_chunks, ChunkWriter};
use backmux::th::pinot::holder::HolderCore;
use backmux::th::pinot::player::PinotPlayer;
use backmux::th::pinot::Codec;

fn read_all_pinot_bytes(pinot_dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut entries = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        let mut kids: Vec<_> = fs::read_dir(dir)
            .expect("read pinot dir")
            .map(|e| e.unwrap().path())
            .collect();
        kids.sort();
        for p in kids {
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p.strip_prefix(base).unwrap().to_string_lossy().into_owned();
                out.push((rel, fs::read(&p).unwrap()));
            }
        }
    }
    walk(pinot_dir, pinot_dir, &mut entries);
    entries
}

fn extract_visible_text(pinot_dir: &Path, target_beat: u64) -> (Vec<String>, Vec<[u32; 6]>) {
    let archive = read_chunks(pinot_dir).expect("decode Pinot5 archive");
    let mut player = PinotPlayer::from_archive(archive);
    player.seek_beat(target_beat).expect("seek beat");
    let view = player.compose_native();
    let mut lines = Vec::new();
    let mut id = 0usize;
    while let Some(rec) = player.get_line(id) {
        lines.push(rec.text.clone());
        id += 1;
    }
    (lines, view.screen.data)
}

fn record_session(
    root: &Path,
    name: &str,
    mode: BehaviorAttachment,
) -> (PathBuf, Vec<MultiplexPacket>, u64) {
    let pinot_dir = root.join(format!("{name}.pinot"));
    fs::create_dir_all(&pinot_dir).expect("mkdir pinot");
    let mut holder = HolderCore::new(12, 48, Codec::Stored, ());
    let mut writer = ChunkWriter::new(&pinot_dir, 1).expect("open chunk");
    let mut sidecar = SidecarRecorder::new(mode, Some(&pinot_dir), 77, 1, 9);

    let mut pkgs = BTreeMap::new();
    pkgs.insert("snow-pack".into(), "aa11bb22".into());
    sidecar.record(
        0,
        SidecarRecord::StreamStart {
            timeline_id: 1,
            semantics_version: SIDECAR_SEMANTICS_VERSION,
            package_digests: pkgs,
            asset_digests: BTreeMap::new(),
            cols: 48,
            rows: 12,
            rng_seed: 0x5EED_0001,
        },
    );

    let script: &[(u64, &[u8])] = &[
        (10_000_000, b"ALPHA_TOKEN_001\r\n"),
        (75_000_000, b"SEARCH_TARGET_LINE_42\r\n"),
        (140_000_000, b"COPY_ME_EXACTLY_999\r\n"),
    ];
    let mut packets = Vec::new();
    for (idx, &(ts_ns, pty_bytes)) in script.iter().enumerate() {
        holder.on_pty_output_at(pty_bytes, ts_ns);
        if let Some(beat_rec) = holder.try_commit_beat_at(ts_ns + SIDECAR_BEAT_NS) {
            writer
                .append(&holder.rec, &beat_rec)
                .expect("append pinot beat");
        }
        // Record behavioral input strictly on sidecar channel (never into PTY or Pinot cells).
        sidecar.record(
            ts_ns + 1_000_000,
            SidecarRecord::ActiveInput {
                effective_step: (idx as u64 + 1) * 15,
                kind: "pointer_path".into(),
                payload_json: format!(r#"{{"col":{},"row":5}}"#, idx * 4),
                source_revision: Some(idx as u64 + 1),
                atomic_group: None,
            },
        );
        if let Some(pkt) = sidecar.flush().expect("flush sidecar") {
            packets.push(pkt);
        }
    }
    sidecar.record(
        200_000_000,
        SidecarRecord::Progress {
            last_contiguous_seq: 4,
            committed_ns: 200_000_000,
            required_terminal_beat: 3,
        },
    );
    if let Some(pkt) = sidecar.flush().expect("flush progress") {
        packets.push(pkt);
    }
    drop(writer);
    (pinot_dir, packets, sidecar.bytes_written())
}

#[test]
fn t2_detached_attached_suppressed_produce_identical_pinot_search_and_copy() {
    let dir = std::env::temp_dir().join(format!(
        "backmux-t2-sidecar-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&dir).expect("mkdir temp");

    let (detached_pinot, detached_pkts, detached_bytes) =
        record_session(&dir, "detached", BehaviorAttachment::Detached);
    let (attached_pinot, attached_pkts, attached_bytes) =
        record_session(&dir, "attached", BehaviorAttachment::Attached);
    let (suppressed_pinot, suppressed_pkts, suppressed_bytes) =
        record_session(&dir, "suppressed", BehaviorAttachment::Suppressed);

    // 1. Ordinary local effects (Detached) and Suppressed emit ZERO behavioral bytes & no .fbeh.
    assert_eq!(detached_bytes, 0);
    assert!(detached_pkts.is_empty());
    assert!(!sidecar_path_for_pinot(&detached_pinot).exists());
    assert_eq!(suppressed_bytes, 0);
    assert!(suppressed_pkts.is_empty());
    assert!(!sidecar_path_for_pinot(&suppressed_pinot).exists());
    assert!(attached_bytes > 0);
    assert!(sidecar_path_for_pinot(&attached_pinot).exists());

    // 2. Recorded Pinot5 terminal archives are BIT-FOR-BIT IDENTICAL across all 3 modes.
    let bytes_det = read_all_pinot_bytes(&detached_pinot);
    let bytes_att = read_all_pinot_bytes(&attached_pinot);
    let bytes_sup = read_all_pinot_bytes(&suppressed_pinot);
    assert!(!bytes_det.is_empty());
    assert_eq!(
        bytes_det, bytes_att,
        "attached behavior altered .pinot bytes"
    );
    assert_eq!(
        bytes_det, bytes_sup,
        "suppressed behavior altered .pinot bytes"
    );

    // 3. Decoded terminal playback, text search, and text copy are identical across all 3 modes.
    let (lines_det, cells_det) = extract_visible_text(&detached_pinot, 10);
    let (lines_att, cells_att) = extract_visible_text(&attached_pinot, 10);
    let (lines_sup, cells_sup) = extract_visible_text(&suppressed_pinot, 10);
    assert_eq!(lines_det, lines_att);
    assert_eq!(lines_det, lines_sup);
    assert_eq!(cells_det, cells_att);
    assert_eq!(cells_det, cells_sup);
    let joined = lines_att.join("\n");
    assert!(
        joined.contains("ALPHA_TOKEN_001"),
        "missing line 1: {joined}"
    );
    assert!(
        joined.contains("SEARCH_TARGET_LINE_42"),
        "search failed: {joined}"
    );
    assert!(
        joined.contains("COPY_ME_EXACTLY_999"),
        "copy failed: {joined}"
    );

    // 4. Sidecar file and live multiplexed channel decode to IDENTICAL ordered records
    //    even under out-of-order delivery and duplicate retransmits!
    let mut pkgs = BTreeMap::new();
    pkgs.insert("snow-pack".into(), "aa11bb22".into());
    let (file_recs, status_ok) = open_sidecar_for_playback(&attached_pinot, true, &pkgs);
    assert_eq!(
        status_ok,
        SidecarPlaybackStatus::Active {
            record_count: file_recs.len()
        }
    );
    let mut mux_bytes = Vec::new();
    for pkt in attached_pkts.iter().rev() {
        mux_bytes.extend_from_slice(&pkt.body);
        mux_bytes.extend_from_slice(&pkt.body); // duplicate retransmit
    }
    let chan_recs = decode_sidecar_chunks(&mux_bytes).expect("decode live channel");
    assert_eq!(file_recs, chan_recs);

    // 5. Disable track -> terminal playback continues, status = Disabled.
    let (recs_dis, status_dis) = open_sidecar_for_playback(&attached_pinot, false, &pkgs);
    assert!(recs_dis.is_empty());
    assert_eq!(status_dis, SidecarPlaybackStatus::Disabled);
    assert!(status_dis.terminal_playback_continues());
    assert_eq!(extract_visible_text(&attached_pinot, 10).0, lines_det);

    // 6. Unavailable package -> terminal playback continues, status = MissingPackage.
    let empty_pkgs = BTreeMap::new();
    let (_, status_pkg) = open_sidecar_for_playback(&attached_pinot, true, &empty_pkgs);
    assert_eq!(
        status_pkg,
        SidecarPlaybackStatus::MissingPackage {
            name: "snow-pack".into(),
            expected_digest: "aa11bb22".into(),
        }
    );
    assert!(status_pkg.terminal_playback_continues());
    assert_eq!(extract_visible_text(&attached_pinot, 10).0, lines_det);

    // 7. Remove behavioral sidecar file -> terminal playback continues, status = MissingTrack.
    let sidecar_file = sidecar_path_for_pinot(&attached_pinot);
    fs::remove_file(&sidecar_file).expect("remove .fbeh");
    let (_, status_missing) = open_sidecar_for_playback(&attached_pinot, true, &pkgs);
    assert_eq!(
        status_missing,
        SidecarPlaybackStatus::MissingTrack { path: sidecar_file }
    );
    assert!(status_missing.terminal_playback_continues());
    assert_eq!(extract_visible_text(&attached_pinot, 10).0, lines_det);

    let _ = fs::remove_dir_all(&dir);
}
