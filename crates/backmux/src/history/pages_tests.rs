use super::*;
use serde_json::json;
use std::fs;
use std::sync::atomic::AtomicBool;
use th::{
    calls::Calls,
    io::FileStorage,
    lifetimes::Runs,
    pinot::{
        archive::PinotArchive,
        block::{flags, BeatRecord, Differential, KeyframeHeader, PinotBlock},
        chunks::ChunkWriter,
        glyphs::GlyphSnapshot,
        player::PinotPlayer,
        recorder::PinotRecorder,
        search_pinot::dump_screen_text,
        vt::PinotVt,
        Codec,
    },
};

fn write_run_chunks(pinot_dir: &Path, start_ns: u64, lines: &[&str], alt_banner: Option<&str>) {
    let run_dir = pinot_dir.join(format!("{start_ns:016x}"));
    fs::create_dir_all(&run_dir).unwrap();
    let mut cw = ChunkWriter::new(&run_dir, start_ns).unwrap();
    let mut rec = PinotRecorder::new(6, 64, Codec::Stored);
    let mut vt = PinotVt::new(6, 64);
    for l in lines {
        vt.feed(&mut rec, format!("{l}\r\n").as_bytes());
    }
    if let Some(banner) = alt_banner {
        vt.feed(&mut rec, format!("\x1b[?1049h\x1b[2J\x1b[1;1H{banner}").as_bytes());
    }
    vt.release_clear_hold(&mut rec);
    let f = rec.commit_beat(0).unwrap();
    cw.append(&rec, &f).unwrap();
    cw.seal().unwrap();
}

#[test]
fn lazy_multi_run_pagination_preserves_global_indices_total_and_page_chars_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let work = dir.path().join("project");
    fs::create_dir_all(&store).unwrap();
    fs::create_dir_all(&work).unwrap();

    let id = "a1b2c3d4e5f6";
    fs::write(
        store.join(format!("{id}.json")),
        serde_json::to_vec(&json!({ "id": id, "name": "multi", "working": work, "argv": ["/bin/sh"] })).unwrap(),
    )
    .unwrap();

    let runs_path = store.join(format!("{id}.runs"));
    let pinot_dir = runs_path.with_extension("pinot");
    let ns1 = 1_000u64;
    let ns2 = 10_000_000_000u64;
    let ns3 = 20_000_000_000u64;
    let long_r3 = format!("{}END_R3", "界".repeat(40_000));
    write_run_chunks(&pinot_dir, ns1, &["r1-0", "r1-1", "r1-2", "r1-3", "r1-4"], None);
    write_run_chunks(&pinot_dir, ns2, &["r2-0", "r2-1", "r2-2", "r2-3", "r2-4"], None);
    write_run_chunks(&pinot_dir, ns3, &["r3-0", "r3-1", "r3-2", &long_r3, "r3-4"], None);

    let file = fs::File::options()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&runs_path)
        .unwrap();
    let mut runs = Runs::open(FileStorage::new(file)).unwrap();
    for ns in [ns1, ns2, ns3] {
        runs.begin_run(ns, th::gop::TRANSPORT_PTY, b"xterm").unwrap();
        runs.end_run(ns + 2 * th::BEAT_NS, 1, 0).unwrap();
    }

    let flag = AtomicBool::new(false);

    // 1. Forward page inside Run 1 emits global indices and exact global total = 15.
    let mut got = Vec::new();
    let (total, saw) = paginate_pinot_runs_with(
        &runs_path,
        false,
        0,
        2,
        &flag,
        |start_ns| th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten(),
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert!(saw);
    assert_eq!(got, vec![(0, "r1-0".into()), (1, "r1-1".into())]);
    assert_eq!(total, 15);

    // 2. Forward page spanning Run 1 -> Run 2 emits true global indices and total = 15.
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        false,
        4,
        3,
        &flag,
        |start_ns| th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten(),
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(got, vec![(4, "r1-4".into()), (5, "r2-0".into()), (6, "r2-1".into())]);
    assert_eq!(total, 15);

    // 3. Reverse tail page (`context = true`) emits true GLOBAL indices (13, 14) and total = 15.
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        true,
        0,
        2,
        &flag,
        |start_ns| th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten(),
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(got, vec![(13, long_r3.clone()), (14, "r3-4".into())]);
    assert_eq!(total, 15);

    // 4. Reverse tail page spanning Run 2 -> Run 3 emits global indices 8..15 and total = 15.
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        true,
        0,
        7,
        &flag,
        |start_ns| th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten(),
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(got.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![8, 9, 10, 11, 12, 13, 14]);
    assert_eq!(got[0].1, "r2-3");
    assert_eq!(got[6].1, "r3-4");
    assert_eq!(total, 15);

    // 5. `limit == 0` preserves exact total and properly detects `!saw_any` fallback.
    got.clear();
    let (total_zero, saw_zero) = paginate_pinot_runs_with(
        &runs_path,
        false,
        0,
        0,
        &flag,
        |start_ns| th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten(),
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert!(saw_zero);
    assert!(got.is_empty());
    assert_eq!(total_zero, 15);
    let (miss_total, miss_saw) =
        paginate_pinot_runs_with(&runs_path, false, 0, 0, &flag, |_| None, |_, _| true).unwrap();
    assert!(!miss_saw);
    assert_eq!(miss_total, 0);

    // 6. End-to-end `Catalog::page` PAGE_CHARS continuation from `context = true` resolves to Run 3!
    let cancel = crate::util::cancel::CancelPipe::new().unwrap();
    let mut cat = Catalog::open(&store, &work, &cancel).unwrap();
    cat.scan(&store, Some("terminal"), None);
    let session = cat.sessions.iter().find(|s| s.id == format!("terminal:{id}")).unwrap();

    let tail = cat.page(session, true, 0, 0, 2).unwrap();
    assert_eq!(tail["total"], 15);
    assert_eq!(tail["messages"].as_array().unwrap().len(), 1);
    assert_eq!(tail["messages"][0]["message"], 13);
    assert_eq!(tail["next"], json!({"offset": 13, "character": 32000}));

    let cont = cat.page(session, false, 13, 32000, 2).unwrap();
    assert_eq!(cont["total"], 15);
    assert_eq!(cont["messages"][0]["message"], 13);
    assert_eq!(cont["messages"][0]["text"], format!("{}END_R3", "界".repeat(8_000)));
    assert_eq!(cont["messages"][1]["message"], 14);
    assert_eq!(cont["messages"][1]["text"], "r3-4");
    assert!(cont["next"].is_null());

    // `limit == 0` through Catalog::page returns exact total and next offset.
    let zero_page = cat.page(session, false, 0, 0, 0).unwrap();
    assert_eq!(zero_page["total"], 15);
    assert!(zero_page["messages"].as_array().unwrap().is_empty());
    assert_eq!(zero_page["next"], json!({"offset": 0}));
}

fn reference_player_lines(archive: &PinotArchive) -> Vec<(u64, String)> {
    let mut player = PinotPlayer::from_archive(archive.clone());
    for blk in &archive.blocks {
        for r in &blk.records {
            player.apply_forward(r).unwrap();
        }
    }
    let mut expected = Vec::new();
    let total_log = (player.logical_head as usize).max(archive.logical.lines.len());
    let skip = usize::from(archive.logical.inherited_rows).min(total_log);
    for id in skip..total_log {
        if let Some(l) = player.get_line(id) {
            if !l.truncated {
                expected.push((id as u64 + 1, l.text.trim_end().to_owned()));
            }
        }
    }
    if player.spatial.h_spatial > 0 {
        let text = dump_screen_text(&player.spatial.grid, &player.glyphs);
        let lines: Vec<&str> = text.lines().collect();
        let live = lines.iter().rposition(|l| !l.is_empty()).map_or(0, |idx| idx + 1);
        for (r, l) in lines[..live].iter().enumerate() {
            expected.push((player.logical_head + r as u64 + 1, (*l).to_owned()));
        }
    }
    expected
}

#[test]
fn visit_pinot_archive_lines_matches_player_across_logical_and_spatial_beats() {
    let mut rec = PinotRecorder::new(10, 60, Codec::Stored);
    let mut vt = PinotVt::new(10, 60);
    for i in 0..8u64 {
        vt.feed(&mut rec, format!("logical line {i:02}\r\n").as_bytes());
        if vt.on_beat_boundary(&mut rec) {
            rec.commit_beat(i);
        }
    }
    vt.feed(&mut rec, b"\x1b[?1049h\x1b[2J\x1b[1;1Hheader alpha \xe2\x9c\x93");
    vt.release_clear_hold(&mut rec);
    rec.commit_beat(10);
    for beat in 11..25u64 {
        vt.feed(&mut rec, format!("\x1b[2;1Hprogress step {beat:02} \u{2605}").as_bytes());
        if vt.on_beat_boundary(&mut rec) {
            rec.commit_beat(beat);
        }
    }
    let archive = rec.finish();

    let expected = reference_player_lines(&archive);
    let flag = AtomicBool::new(false);
    let mut actual = Vec::new();
    visit_pinot_archive_lines(&archive, &flag, None, |hit_line, text| {
        actual.push((hit_line, text.to_owned()));
        true
    })
    .unwrap();
    assert_eq!(actual, expected);
    assert!(actual.iter().any(|(_, t)| t.contains("progress step 24 ★")));
}

#[test]
fn visit_pinot_archive_lines_matches_player_across_spatial_rotate() {
    let mut rec = PinotRecorder::new(14, 60, Codec::Stored);
    let mut vt = PinotVt::new(14, 60);
    vt.feed(&mut rec, b"\r\x1b[J\x1b[14;1Hfooter\x1b[Halpha-hdr row-00\r\nrow-01 beta-hdr");
    vt.release_clear_hold(&mut rec);
    rec.commit_beat(0);
    for i in 2..20u64 {
        let filler: String = (0..40)
            .map(|c| (b'a' + (((i as usize) * 5 + c * 3) % 26) as u8) as char)
            .collect();
        vt.feed(&mut rec, format!("\r\nrotate-row-{i:02} {filler}").as_bytes());
        rec.commit_beat(i);
    }
    let archive = rec.finish();

    let expected = reference_player_lines(&archive);
    let flag = AtomicBool::new(false);
    let mut actual = Vec::new();
    visit_pinot_archive_lines(&archive, &flag, None, |hit_line, text| {
        actual.push((hit_line, text.to_owned()));
        true
    })
    .unwrap();
    assert_eq!(actual, expected);
    assert!(actual.iter().any(|(_, t)| t.contains("rotate-row-19")));
}

#[test]
fn final_spatial_preserves_explicit_glyph_snapshot_and_rejects_header_mismatch() {
    // 1. Keyframe with explicit GlyphSnapshot AND inline 0xF5 glyph in spatial_snapshot:
    //    slot 96 resolves from the explicit snapshot ("★") rather than being wiped by 0xF5 ("✗").
    let mut snap_bytes = vec![0xf5];
    snap_bytes.extend_from_slice("✗".as_bytes());
    snap_bytes.push(0xff);
    let kf_rec = BeatRecord {
        beat_in_block: 0,
        flags: flags::KEYFRAME | flags::HAS_GLYPHS,
        keyframe: Some(KeyframeHeader {
            kf_major: 1,
            term_rows: 1,
            term_cols: 4,
            spatial_h: 1,
            spatial_snapshot: snap_bytes,
            ..Default::default()
        }),
        glyphs: Some(GlyphSnapshot { epoch: 1, entries: vec!["★".into()] }),
        ..Default::default()
    };
    let mut archive = PinotArchive::new(1, 4, Codec::Stored);
    let mut blk = PinotBlock::new(0, 4, 1, 0);
    blk.push(kf_rec);
    archive.blocks.push(blk);
    archive.total_beats = 1;

    let expected = reference_player_lines(&archive);
    let flag = AtomicBool::new(false);
    let mut actual = Vec::new();
    visit_pinot_archive_lines(&archive, &flag, None, |hit_line, text| {
        actual.push((hit_line, text.to_owned()));
        true
    })
    .unwrap();
    assert_eq!(actual, expected);
    assert_eq!(actual, vec![(1, "★".to_owned())]);

    // 2. Malformed final differential header (spatial_h mismatch) fails closed with UNREADABLE.
    archive.blocks[0].push(BeatRecord {
        beat_in_block: 1,
        flags: flags::DIFFERENTIAL,
        differential: Some(Differential {
            base_kf_major: 1,
            spatial_w: 4,
            spatial_h: 3, // mismatches spatial.h_spatial == 1
            spatial_flags: 0,
            ..Default::default()
        }),
        ..Default::default()
    });
    archive.total_beats = 2;
    let err = visit_pinot_archive_lines(&archive, &flag, None, |_, _| true).unwrap_err();
    assert_eq!(err, UNREADABLE);
}
