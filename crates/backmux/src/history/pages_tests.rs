use super::*;
use serde_json::json;
use std::fs;
use std::sync::atomic::AtomicBool;
use th::{
    calls::Calls,
    io::FileStorage,
    lifetimes::Runs,
    pinot::{
        chunks::ChunkWriter,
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
fn lazy_multi_run_pagination_opens_only_needed_runs() {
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
    write_run_chunks(&pinot_dir, ns1, &["r1-0", "r1-1", "r1-2", "r1-3", "r1-4"], None);
    write_run_chunks(&pinot_dir, ns2, &["r2-0", "r2-1", "r2-2", "r2-3", "r2-4"], None);
    write_run_chunks(&pinot_dir, ns3, &["r3-0", "r3-1", "r3-2", "r3-3", "r3-4"], None);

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

    // 1. Forward page inside Run 1 stops after Run 1 (never opens Run 2 or Run 3).
    let mut opened = Vec::new();
    let mut got = Vec::new();
    let (total, saw) = paginate_pinot_runs_with(
        &runs_path,
        false,
        0,
        2,
        &flag,
        |start_ns| {
            opened.push(start_ns);
            th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten()
        },
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert!(saw);
    assert_eq!(opened, vec![ns1]);
    assert_eq!(got, vec![(0, "r1-0".into()), (1, "r1-1".into())]);
    assert!(total > 2);

    // 2. Forward page ending exactly at Run 1 boundary peeks Run 2 for `next`, never opens Run 3.
    opened.clear();
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        false,
        0,
        5,
        &flag,
        |start_ns| {
            opened.push(start_ns);
            th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten()
        },
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(opened, vec![ns1, ns2]);
    assert_eq!(got.len(), 5);
    assert!(total > 5);

    // 3. Forward page spanning Run 1 -> Run 2 never opens Run 3.
    opened.clear();
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        false,
        4,
        3,
        &flag,
        |start_ns| {
            opened.push(start_ns);
            th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten()
        },
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(opened, vec![ns1, ns2]);
    assert_eq!(got, vec![(4, "r1-4".into()), (5, "r2-0".into()), (6, "r2-1".into())]);
    assert!(total > 7);

    // 4. Reverse tail page satisfied inside Run 3 never opens Run 2 or Run 1.
    opened.clear();
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        true,
        0,
        2,
        &flag,
        |start_ns| {
            opened.push(start_ns);
            th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten()
        },
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(opened, vec![ns3]);
    assert_eq!(got, vec![(3, "r3-3".into()), (4, "r3-4".into())]);
    assert_eq!(total, 5);

    // 5. Reverse tail page spanning Run 3 -> Run 2 never opens Run 1.
    opened.clear();
    got.clear();
    let (total, _) = paginate_pinot_runs_with(
        &runs_path,
        true,
        0,
        7,
        &flag,
        |start_ns| {
            opened.push(start_ns);
            th::pinot::chunks::at_time(&pinot_dir, start_ns).ok().flatten()
        },
        |i, text| {
            got.push((i, text.to_owned()));
            true
        },
    )
    .unwrap();
    assert_eq!(opened, vec![ns3, ns2]);
    assert_eq!(
        got.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>(),
        vec!["r2-3", "r2-4", "r3-0", "r3-1", "r3-2", "r3-3", "r3-4"]
    );
    assert_eq!(total, 10);

    // 6. End-to-end Catalog::page forward + tail pagination across runs.
    let cancel = crate::util::cancel::CancelPipe::new().unwrap();
    let mut cat = Catalog::open(&store, &work, &cancel).unwrap();
    cat.scan(&store, Some("terminal"), None);
    let session = cat.sessions.iter().find(|s| s.id == format!("terminal:{id}")).unwrap();
    let p1 = cat.page(session, false, 0, 0, 2).unwrap();
    assert_eq!(p1["messages"][0]["text"], "r1-0");
    assert_eq!(p1["messages"][1]["text"], "r1-1");
    assert_eq!(p1["next"]["offset"], 2);
    let tail = cat.page(session, true, 0, 0, 2).unwrap();
    assert_eq!(tail["messages"][0]["text"], "r3-3");
    assert_eq!(tail["messages"][1]["text"], "r3-4");
    assert!(tail["next"].is_null());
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
    // Enter alt screen and produce multiple beats (keyframe + differentials + Unicode).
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

    // Reference output from full PinotPlayer forward replay.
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
