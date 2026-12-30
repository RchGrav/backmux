//! T2 (#189) Backmux Pinot5 isolation, text search/copy invariance, interleaved lossless
//! signed-delta codec, cross-repo `FBEH v1` FluiTTY schema interoperability, and graceful
//! missing/incompatible behavioral sidecar playback tests (`TIMING.md` §T2).
use super::*;
use backmux::th::pinot::chunks::{read_chunks, ChunkWriter};
use backmux::th::pinot::holder::HolderCore;
use backmux::th::pinot::player::PinotPlayer;
use backmux::th::pinot::Codec;

const SAMPLE_DIGEST_HEX: &str = "aa11bb22cc33dd44ee55ff6600112233445566778899aabbccddeeff00112233";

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
    pkgs.insert("snow-pack".into(), SAMPLE_DIGEST_HEX.into());
    sidecar.record(
        0,
        SidecarRecord::stream_start_default(77, 1, 1, 48, 12, 0x5EED_0001, pkgs),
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
        let ev_ns = ts_ns + 1_000_000;
        let seq = sidecar.next_sequence();
        sidecar.record(
            ev_ns,
            SidecarRecord::ActiveInput {
                sequence: seq,
                beat: ev_ns / SIDECAR_BEAT_NS,
                offset_ns: ev_ns % SIDECAR_BEAT_NS,
                precision: "Nanoseconds".into(),
                target_json: "\"Global\"".into(),
                effective_step: (idx as u64 + 1) * 15,
                phase_remainder: "0".into(),
                payload_json: format!(
                    r#"{{"PointerPath":{{"coord_space":"TerminalCell","source_id":1,"view_id":1,"precision":"Nanoseconds","waypoints":[{{"offset_ns":{},"col":{},"row":5.0,"button":2,"is_secondary":true,"phase":"Down"}}]}}}}"#,
                    ev_ns % SIDECAR_BEAT_NS,
                    idx * 4
                ),
                source_revision: Some(WireSourceRevision {
                    pane_id: 1,
                    buffer_epoch: 1,
                    alt_screen: false,
                    commit_seq: idx as u64 + 1,
                    output_seq: idx as u64 + 1,
                }),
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
            simulation_digest: None,
            last_contiguous_seq: 4,
            committed_ns: 200_000_000,
            required_sources: vec![WireSourceRevision {
                pane_id: 1,
                buffer_epoch: 1,
                alt_screen: false,
                commit_seq: 3,
                output_seq: 3,
            }],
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

    assert_eq!(detached_bytes, 0);
    assert!(detached_pkts.is_empty());
    assert!(!sidecar_path_for_pinot(&detached_pinot).exists());
    assert_eq!(suppressed_bytes, 0);
    assert!(suppressed_pkts.is_empty());
    assert!(!sidecar_path_for_pinot(&suppressed_pinot).exists());
    assert!(attached_bytes > 0);
    assert!(sidecar_path_for_pinot(&attached_pinot).exists());
    use std::os::unix::fs::PermissionsExt;
    let meta = fs::metadata(sidecar_path_for_pinot(&attached_pinot)).unwrap();
    assert_eq!(meta.permissions().mode() & 0o077, 0);

    let bytes_det = read_all_pinot_bytes(&detached_pinot);
    let bytes_att = read_all_pinot_bytes(&attached_pinot);
    let bytes_sup = read_all_pinot_bytes(&suppressed_pinot);
    assert!(!bytes_det.is_empty());
    assert_eq!(bytes_det, bytes_att);
    assert_eq!(bytes_det, bytes_sup);

    let (lines_det, cells_det) = extract_visible_text(&detached_pinot, 10);
    let (lines_att, cells_att) = extract_visible_text(&attached_pinot, 10);
    let (lines_sup, cells_sup) = extract_visible_text(&suppressed_pinot, 10);
    assert_eq!(lines_det, lines_att);
    assert_eq!(lines_det, lines_sup);
    assert_eq!(cells_det, cells_att);
    assert_eq!(cells_det, cells_sup);
    let joined = lines_att.join("\n");
    assert!(joined.contains("ALPHA_TOKEN_001"));
    assert!(joined.contains("SEARCH_TARGET_LINE_42"));
    assert!(joined.contains("COPY_ME_EXACTLY_999"));

    let mut pkgs = BTreeMap::new();
    pkgs.insert("snow-pack".into(), SAMPLE_DIGEST_HEX.into());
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
        mux_bytes.extend_from_slice(&pkt.body);
    }
    let chan_recs = decode_sidecar_chunks(&mux_bytes).expect("decode live channel");
    assert_eq!(file_recs, chan_recs);

    let (recs_dis, status_dis) = open_sidecar_for_playback(&attached_pinot, false, &pkgs);
    assert!(recs_dis.is_empty());
    assert_eq!(status_dis, SidecarPlaybackStatus::Disabled);
    assert!(status_dis.terminal_playback_continues());

    let (_, status_pkg) = open_sidecar_for_playback(&attached_pinot, true, &BTreeMap::new());
    assert_eq!(
        status_pkg,
        SidecarPlaybackStatus::MissingPackage {
            name: "snow-pack".into(),
            expected_digest: SAMPLE_DIGEST_HEX.into(),
        }
    );
    assert!(status_pkg.terminal_playback_continues());

    let sidecar_file = sidecar_path_for_pinot(&attached_pinot);
    // A previous engine's frame still has valid FBEH framing and CRC.
    // Reject it before replay, without disturbing native Pinot playback.
    let mut old = file_recs[0].clone();
    let SidecarRecord::StreamStart {
        semantics_version, ..
    } = &mut old.record
    else {
        panic!("expected stream header");
    };
    let previous = SIDECAR_SEMANTICS_VERSION - 1;
    *semantics_version = previous;
    let bytes = encode_sidecar_chunk(old.key.session_id, old.key.stream_epoch, &[old]).unwrap();
    fs::write(&sidecar_file, bytes).unwrap();
    let (records, status) = open_sidecar_for_playback(&attached_pinot, true, &pkgs);
    assert!(records.is_empty() && status.terminal_playback_continues());
    assert_eq!(
        status,
        SidecarPlaybackStatus::IncompatibleSemantics {
            found: previous,
            supported: SIDECAR_SEMANTICS_VERSION
        }
    );
    assert_eq!(
        extract_visible_text(&attached_pinot, 10),
        (lines_att, cells_att)
    );

    fs::remove_file(&sidecar_file).expect("remove .fbeh");
    let (_, status_missing) = open_sidecar_for_playback(&attached_pinot, true, &pkgs);
    assert_eq!(
        status_missing,
        SidecarPlaybackStatus::MissingTrack { path: sidecar_file }
    );
    assert!(status_missing.terminal_playback_continues());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn t2_interleaved_seq_offset_and_fluitty_fbeh_v1_schema_cross_decode_all_four_kinds() {
    // Gate 1 c1278 #2 + #3 regression:
    // 1) Interleaved Down@1ms (seq 2) + Progress@0ms (seq 3) + Checkpoint@0ms (seq 4)
    //    must roundtrip all 4 records losslessly without clamping negative offset deltas.
    // 2) Exact FluiTTY `BehaviorRecord` JSON schema (`#[serde(tag = "kind")]`) for ALL 4 kinds
    //    (`StreamStart`, `ActiveInput`, `Progress`, `Checkpoint`) decodes cleanly in Backmux!
    let mut rec = SidecarRecorder::new(BehaviorAttachment::Attached, None, 88, 1, 7);
    let mut pkgs = BTreeMap::new();
    pkgs.insert("pkg-a".into(), SAMPLE_DIGEST_HEX.into());
    rec.record(
        0,
        SidecarRecord::stream_start_default(88, 1, 1, 80, 24, 0x7200_00C2, pkgs),
    );
    rec.record(
        1_000_000,
        SidecarRecord::ActiveInput {
            sequence: 2,
            beat: 0,
            offset_ns: 1_000_000,
            precision: "Nanoseconds".into(),
            target_json: "\"Global\"".into(),
            effective_step: 1,
            phase_remainder: "0".into(),
            payload_json: r#"{"PointerPath":{"coord_space":"TerminalCell","source_id":1,"view_id":1,"precision":"Nanoseconds","waypoints":[{"offset_ns":1000000,"col":12.0,"row":8.0,"button":2,"is_secondary":true,"phase":"Down"}]}}"#.into(),
            source_revision: None,
            atomic_group: None,
        },
    );
    rec.record(
        0,
        SidecarRecord::Progress {
            simulation_digest: None,
            last_contiguous_seq: 2,
            committed_ns: 0,
            required_sources: vec![],
        },
    );
    rec.record(
        0,
        SidecarRecord::Checkpoint {
            cut_ns: 0,
            cut_tick: 0,
            cut_sequence: 3,
            pre_boundary_input: false,
            source_refs: vec![],
            clock_phase: WireClock::default(),
            rng_state: BTreeMap::new(),
            simulation_digest: SAMPLE_DIGEST_HEX.into(),
            payload_bytes: vec![9, 8, 7],
        },
    );
    let pkt = rec.flush().unwrap().expect("chunk");
    let decoded = decode_sidecar_chunks(&pkt.body).expect("decode interleaved 4-kind chunk");
    assert_eq!(decoded.len(), 4);
    let seqs_offs: Vec<(u64, u64)> = decoded
        .iter()
        .map(|r| (r.key.sequence, r.offset_ns))
        .collect();
    assert_eq!(seqs_offs, vec![(1, 0), (2, 1_000_000), (3, 0), (4, 0)]);

    // Directly feed literal JSON payloads produced by FluiTTY's `#[serde(tag = "kind")]`
    // `BehaviorRecord` for ALL 4 kinds into `SidecarRecord::from_json_bytes`.
    let fluitty_progress = br#"{"kind":"Progress","last_contiguous_seq":3,"committed_ns":50000000,"required_sources":[{"pane_id":1,"buffer_epoch":1,"alt_screen":false,"commit_seq":5,"output_seq":0}]}"#;
    let p = SidecarRecord::from_json_bytes(fluitty_progress).expect("decode FluiTTY Progress");
    assert_eq!(
        p,
        SidecarRecord::Progress {
            simulation_digest: None,
            last_contiguous_seq: 3,
            committed_ns: 50_000_000,
            required_sources: vec![WireSourceRevision {
                pane_id: 1,
                buffer_epoch: 1,
                alt_screen: false,
                commit_seq: 5,
                output_seq: 0,
            }],
        }
    );
    let fluitty_cp = br#"{"kind":"Checkpoint","cut_ns":62500000,"cut_tick":15,"cut_sequence":4,"boundary_phase":"PreBoundaryInput","source_refs":[],"clock_phase":{"rate_num":480,"rate_den":1,"paused":true,"total_steps":99,"elapsed_sim_ns":62500000,"remainder":"123456789"},"rng_state":{"gust:7":[1,2,3,4]},"simulation_digest":[170,17,187,34,204,51,221,68,238,85,255,102,0,17,34,51,68,85,102,119,136,153,170,187,204,221,238,255,0,17,34,51],"snapshot_payload":[1,2,3]}"#;
    let cp = SidecarRecord::from_json_bytes(fluitty_cp).expect("decode FluiTTY Checkpoint");
    let mut expected_rng = BTreeMap::new();
    expected_rng.insert("gust:7".into(), [1, 2, 3, 4]);
    assert_eq!(
        cp,
        SidecarRecord::Checkpoint {
            cut_ns: 62_500_000,
            cut_tick: 15,
            cut_sequence: 4,
            pre_boundary_input: true,
            source_refs: vec![],
            clock_phase: WireClock {
                rate_num: 480,
                rate_den: 1,
                paused: true,
                total_steps: 99,
                elapsed_sim_ns: 62_500_000,
                remainder: "123456789".into(),
            },
            rng_state: expected_rng,
            simulation_digest: SAMPLE_DIGEST_HEX.into(),
            payload_bytes: vec![1, 2, 3],
        }
    );
    // Gate 1 c1423: re-encoding nondefault 480 Hz / non-zero remainder / rng_state MUST be lossless!
    let cp_reencoded = cp.to_json_bytes().expect("re-encode Checkpoint");
    assert_eq!(
        SidecarRecord::from_json_bytes(&cp_reencoded).expect("roundtrip Checkpoint"),
        cp
    );

    // Nondefault 480 Hz StreamStart + nondefault ActiveInput (Microseconds, Node target, remainder).
    let nondefault_start = br#"{"kind":"StreamStart","session_id":77,"timeline_id":9,"stream_epoch":2,"engine_semantics_version":1,"package_digests":[{"name":"p","schema_version":3,"digest":[170,17,187,34,204,51,221,68,238,85,255,102,0,17,34,51,68,85,102,119,136,153,170,187,204,221,238,255,0,17,34,51]}],"asset_digests":[{"asset_id":"svg-1","kind":"SvgGeometry","version":4,"digest":[170,17,187,34,204,51,221,68,238,85,255,102,0,17,34,51,68,85,102,119,136,153,170,187,204,221,238,255,0,17,34,51]}],"world_dims":{"cols":120,"rows":40,"playable_bounds":{"row_start":1,"row_end":39,"col_start":2,"col_end":118},"cell_px_w":10,"cell_px_h":20,"units":"custom-px"},"arithmetic_policy":{"float_format":"f64","rounding_mode":"rne","fma_contraction":true,"int_overflow":"wrap","transcendentals":"poly","worker_merge_order":"id"},"time_domains":[{"domain_id":0,"name":"primary","clock":{"rate_num":480,"rate_den":1,"paused":false,"total_steps":12,"elapsed_sim_ns":25000000,"remainder":"987654321"}}],"rng_algorithm":"custom-rng","rng_seed":999,"rng_streams":{"s:1":[5,6,7,8]}}"#;
    let st = SidecarRecord::from_json_bytes(nondefault_start).expect("decode 480Hz StreamStart");
    let mut malformed: serde_json::Value = serde_json::from_slice(nondefault_start).unwrap();
    malformed["engine_semantics_version"] =
        serde_json::json!((1_u64 << 32) + u64::from(SIDECAR_SEMANTICS_VERSION));
    assert!(SidecarRecord::from_json_bytes(&serde_json::to_vec(&malformed).unwrap()).is_err());
    let st_rt = SidecarRecord::from_json_bytes(&st.to_json_bytes().unwrap()).unwrap();
    assert_eq!(st_rt, st);
    let nondefault_inp = br#"{"kind":"ActiveInput","sequence":5,"beat":1,"offset_ns":500,"precision":"Microseconds","target":{"Node":{"instance":7,"node":3}},"effective_step":44,"phase_remainder":"555666777","payload":{"Impulse":{"center":[1.0,2.0,0.0],"radius":3.0,"impulse":[4.0,5.0,0.0],"material":2}},"source_revision":null,"atomic_group":42}"#;
    let inp =
        SidecarRecord::from_json_bytes(nondefault_inp).expect("decode nondefault ActiveInput");
    let inp_rt = SidecarRecord::from_json_bytes(&inp.to_json_bytes().unwrap()).unwrap();
    assert_eq!(inp_rt, inp);

    // Golden cross-decoder binary chunk emitted directly by FluiTTY (`encode_sidecar_bytes`)
    // covering ALL 4 `FBEH v1` record kinds (StreamStart, ActiveInput@1ms, Progress@0ms,
    // Checkpoint@0ms) MUST decode losslessly through Backmux's `decode_sidecar_chunks`!
    const FLUITTY_GOLDEN_FBEH_V1: &str = concat!(
        "4642454801005801ba0f00040200000001b8067b226b696e64223a2253747265616d5374617274222c2273657373696f",
        "6e5f6964223a38382c2274696d656c696e655f6964223a312c2273747265616d5f65706f6368223a312c22656e67696e",
        "655f73656d616e746963735f76657273696f6e223a312c227061636b6167655f64696765737473223a5b5d2c22617373",
        "65745f64696765737473223a5b5d2c22776f726c645f64696d73223a7b22636f6c73223a38302c22726f7773223a3234",
        "2c22706c617961626c655f626f756e6473223a7b22726f775f7374617274223a302c22726f775f656e64223a32342c22",
        "636f6c5f7374617274223a302c22636f6c5f656e64223a38307d2c2263656c6c5f70785f77223a382c2263656c6c5f70",
        "785f68223a31362c22756e697473223a227465726d696e616c2d63656c6c732d616e642d3278342d737562706978656c",
        "73227d2c2261726974686d657469635f706f6c696379223a7b22666c6f61745f666f726d6174223a2269656565373534",
        "2d62696e61727933322d62696e6172793634222c22726f756e64696e675f6d6f6465223a22726f756e642d746965732d",
        "746f2d6576656e222c22666d615f636f6e7472616374696f6e223a66616c73652c22696e745f6f766572666c6f77223a",
        "22636865636b65642d753132382d74696d652d73617475726174696e672d636f756e74657273222c227472616e736365",
        "6e64656e74616c73223a2263616e6f6e6963616c2d6c69626d2d6f722d66697865642d706f6c79222c22776f726b6572",
        "5f6d657267655f6f72646572223a2263616e6f6e6963616c2d69642d736f72746564227d2c2274696d655f646f6d6169",
        "6e73223a5b7b22646f6d61696e5f6964223a302c226e616d65223a227072696d617279222c22636c6f636b223a7b2272",
        "6174655f6e756d223a3234302c22726174655f64656e223a312c22706175736564223a66616c73652c22746f74616c5f",
        "7374657073223a302c22656c61707365645f73696d5f6e73223a302c2272656d61696e646572223a2230227d7d5d2c22",
        "726e675f616c676f726974686d223a22786f736869726f32353673732d73706c69746d697836342d7631222c22726e67",
        "5f73656564223a34322c22726e675f73747265616d73223a7b7d7d0280897a010002df037b226b696e64223a22416374",
        "697665496e707574222c2273657175656e6365223a322c2262656174223a302c226f66667365745f6e73223a31303030",
        "3030302c22707265636973696f6e223a224e616e6f7365636f6e6473222c22746172676574223a22476c6f62616c222c",
        "226566666563746976655f73746570223a312c2270686173655f72656d61696e646572223a2230222c227061796c6f61",
        "64223a7b22506f696e74657250617468223a7b22636f6f72645f7370616365223a225465726d696e616c43656c6c222c",
        "22736f757263655f6964223a312c22766965775f6964223a312c22707265636973696f6e223a224e616e6f7365636f6e",
        "6473222c22776179706f696e7473223a5b7b226f66667365745f6e73223a313030303030302c22636f6c223a31322e30",
        "2c22726f77223a382e302c22627574746f6e223a322c2269735f7365636f6e64617279223a747275652c227068617365",
        "223a22446f776e227d5d7d7d2c22736f757263655f7265766973696f6e223a7b2270616e655f6964223a312c22627566",
        "6665725f65706f6368223a322c22616c745f73637265656e223a66616c73652c22636f6d6d69745f736571223a352c22",
        "6f75747075745f736571223a397d2c2261746f6d69635f67726f7570223a6e756c6c7d02ff887a020003a1017b226b69",
        "6e64223a2250726f6772657373222c226c6173745f636f6e746967756f75735f736571223a322c22636f6d6d69747465",
        "645f6e73223a302c2272657175697265645f736f7572636573223a5b7b2270616e655f6964223a312c22627566666572",
        "5f65706f6368223a322c22616c745f73637265656e223a66616c73652c22636f6d6d69745f736571223a352c226f7574",
        "7075745f736571223a397d5d7d0200030004e0037b226b696e64223a22436865636b706f696e74222c226375745f6e73",
        "223a302c226375745f7469636b223a302c226375745f73657175656e6365223a332c22626f756e646172795f70686173",
        "65223a22506f7374426f756e64617279496e707574222c22736f757263655f72656673223a5b7b2270616e655f696422",
        "3a312c226275666665725f65706f6368223a322c22616c745f73637265656e223a66616c73652c22636f6d6d69745f73",
        "6571223a352c226f75747075745f736571223a397d5d2c22636c6f636b5f7068617365223a7b22726174655f6e756d22",
        "3a3234302c22726174655f64656e223a312c22706175736564223a66616c73652c22746f74616c5f7374657073223a30",
        "2c22656c61707365645f73696d5f6e73223a302c2272656d61696e646572223a2230227d2c22726e675f737461746522",
        "3a7b7d2c2273696d756c6174696f6e5f646967657374223a5b3137302c31372c3138372c33342c3230342c35312c3232",
        "312c36382c3233382c38352c3235352c3130322c302c31372c33342c35312c36382c38352c3130322c3131392c313336",
        "2c3135332c3137302c3138372c3230342c3232312c3233382c3235352c302c31372c33342c35315d2c22736e61707368",
        "6f745f7061796c6f6164223a5b312c322c335d7d3d53d601",
    );
    let fl_bytes: Vec<u8> = FLUITTY_GOLDEN_FBEH_V1
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap())
        .collect();
    let fl_recs = decode_sidecar_chunks(&fl_bytes).expect("decode FluiTTY FBEH v1 golden chunk");
    assert_eq!(fl_recs.len(), 4);
    assert_eq!(
        fl_recs
            .iter()
            .map(|r| (r.key.sequence, r.offset_ns, r.record.tag()))
            .collect::<Vec<_>>(),
        vec![(1, 0, 0), (2, 1_000_000, 1), (3, 0, 2), (4, 0, 3)]
    );
}

#[test]
fn t2_live_packet_queue_backpressure_never_silently_evicts_committed_seq_1() {
    let mut rec = SidecarRecorder::new(BehaviorAttachment::Attached, None, 505, 1, 1);
    let make_input = |seq: u64| SidecarRecord::ActiveInput {
        sequence: seq,
        beat: (seq * 1_000_000) / SIDECAR_BEAT_NS,
        offset_ns: (seq * 1_000_000) % SIDECAR_BEAT_NS,
        precision: "Nanoseconds".into(),
        target_json: "\"Global\"".into(),
        effective_step: seq,
        phase_remainder: "0".into(),
        payload_json: format!(
            r#"{{"Impulse":{{"center":[{seq}.0,1.0,0.0],"radius":1.0,"impulse":[0.0,1.0,0.0],"material":1}}}}"#
        ),
        source_revision: None,
        atomic_group: None,
    };

    // Fill the bounded live queue completely (64 committed ActiveInput packets).
    for seq in 1..=64u64 {
        assert_eq!(rec.record(seq * 1_000_000, make_input(seq)), Some(seq));
        assert!(rec.flush().expect("flush within capacity").is_some());
    }
    assert_eq!(rec.queued_packet_count(), 64);

    // 65th ActiveInput MUST trigger explicit backpressure Err rather than silently evicting seq 1.
    assert_eq!(rec.record(65 * 1_000_000, make_input(65)), Some(65));
    let err = rec
        .flush()
        .expect_err("65th packet must fail with explicit backpressure error");
    assert!(
        err.contains("queue full") && err.contains("backpressure"),
        "unexpected backpressure error: {err}"
    );
    assert_eq!(rec.queued_packet_count(), 64);
    assert_eq!(
        rec.pending_record_count(),
        1,
        "backpressured seq 65 must stay buffered in pending, never dropped"
    );

    // First drained packet MUST still be seq 1 (NEVER seq 2!).
    let first_pkt = rec.drain_packet().expect("seq 1 must remain intact");
    let first_recs = decode_sidecar_chunks(&first_pkt.body).expect("decode seq 1");
    assert_eq!(first_recs.len(), 1);
    assert_eq!(first_recs[0].key.sequence, 1);

    // After freeing a slot, recording seq 66 and retrying flush succeeds and delivers 65+66 cleanly.
    assert_eq!(rec.record(66 * 1_000_000, make_input(66)), Some(66));
    assert!(rec.flush().expect("flush after drain").is_some());
    assert_eq!(rec.pending_record_count(), 0);

    let mut seen = vec![first_recs[0].key.sequence];
    while let Some(pkt) = rec.drain_packet() {
        for r in decode_sidecar_chunks(&pkt.body).expect("decode drained packet") {
            seen.push(r.key.sequence);
        }
    }
    assert_eq!(seen, (1..=66u64).collect::<Vec<_>>());
}
