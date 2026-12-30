//! Targeted regression tests for Wave 10 blockers `#41` and `#43`.

use crate::holder::broker_tap::{BrokerTap, TapPeek};
use std::time::{SystemTime, UNIX_EPOCH};
use th::pinot::wire::WireFrame;
#[cfg(feature = "web")]
use crate::web::cord_ws::{seek_cord, CordRegistry};
#[cfg(feature = "web")]
use th::pinot::{
    block::BeatRecord, holder::HolderCore, player::PinotPlayer,
    search_pinot::{cat_archive, dump_screen_text, search_archive},
    spool::SpoolDir, wire::TimedFrameKind, Codec, Tick,
};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("bm-w10-{tag}-{}-{ns}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn broker_tap_peek_consume_preserves_large_paste_and_ordering_under_backpressure() {
    let dir = temp_dir("tap41");
    let sock = dir.join("tap.sock");
    let tap = BrokerTap::open(&sock, 24, 80, true).unwrap();

    // Connect an operator PNSTRM01 client and send 8192B UpPaste + UpText("!").
    let mut sock_c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    use std::io::Write;
    sock_c.write_all(&th::pinot::wire::encode_handshake(th::pinot::wire::caps::ROLE_CONTROL)).unwrap();
    let paste = vec![b'a'; 8192];
    sock_c.write_all(&WireFrame::UpPaste(paste.clone()).encode()).unwrap();
    sock_c.write_all(&WireFrame::UpText(b"!".to_vec()).encode()).unwrap();
    sock_c.flush().unwrap();

    let want: Vec<u8> = {
        let mut v = paste;
        v.push(b'!');
        v
    };
    let mut got = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut simulated_retry = false;
    while got.len() < want.len() && std::time::Instant::now() < deadline {
        match tap.peek_action(4096) {
            Some(TapPeek::Input(chunk)) => {
                // Simulate broker backpressure: reject first peek without consuming!
                if !simulated_retry {
                    simulated_retry = true;
                    assert_eq!(chunk.len(), 4096);
                    continue;
                }
                got.extend_from_slice(&chunk);
                tap.consume_action(chunk.len());
            }
            Some(_) => tap.consume_action(0),
            None => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    }
    assert!(simulated_retry, "expected backpressure retry");
    assert_eq!(got.len(), want.len(), "input truncated or lost under 4096B slices");
    assert_eq!(got, want, "input bytes reordered or corrupted");

    drop(sock_c);
    drop(tap);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "web")]
#[test]
fn cord_registry_preserves_timed_open_and_sealed_blocks_across_beat_240() {
    let dir = temp_dir("cord43");
    let cords = CordRegistry::new(&dir);
    let (_tok, spool_dir) = cords.register("c43", Some("secret-tok")).unwrap();
    let mut holder = HolderCore::new(6, 40, Codec::Stored, ());

    // Initial empty resync + commit beat 10 ("ALPHA_10"), beat 128 ("CORD_LIVE_888"), beat 250 ("OMEGA_250").
    cords.ingest_for_test("c43", &WireFrame::Welcome(holder.welcome()));
    cords.ingest_for_test("c43", &holder.timed_resync_frame(TimedFrameKind::LiveResync));

    // Seed an empty spool (meta.bin only) to prove empty spool never hides open history.
    let mut spool = SpoolDir::open_or_create(&spool_dir, 6, 40, Codec::Stored).unwrap();

    holder.on_pty_output(b"ALPHA_10\r\n");
    let rec10 = holder.try_commit_beat_at(10 * th::pinot::BEAT_NS).unwrap();
    let mut enc10 = Vec::new();
    rec10.encode(&mut enc10);
    cords.ingest_for_test("c43", &holder.timed_live_frame(10, enc10));

    holder.on_pty_output(b"CORD_LIVE_888\r\n");
    let rec128 = holder.try_commit_beat_at(128 * th::pinot::BEAT_NS).unwrap();
    let mut enc128 = Vec::new();
    rec128.encode(&mut enc128);
    cords.ingest_for_test("c43", &holder.timed_live_frame(128, enc128));

    // Before sealing beat 240: seek 128 must contain CORD_LIVE_888 (not empty 21B kf!).
    let (_d128, f128, _) = seek_cord(&cords, "c43", Tick::from_beat(128).0).expect("seek 128");
    assert!(f128.len() > 30, "expected real keyframe at beat 128, got {}B", f128.len());
    let (r128, _) = BeatRecord::decode(&f128, 0).unwrap();
    let t128 = render_single_kf(&r128, 6, 40);
    assert!(t128.contains("CORD_LIVE_888"), "beat 128 missing CORD_LIVE_888: {t128:?}");

    // Cross beat 240 (seals block 0 into spool), keep block 1 open at beat 250!
    holder.on_pty_output(b"OMEGA_250\r\n");
    let rec250 = holder.try_commit_beat_at(250 * th::pinot::BEAT_NS).unwrap();
    let mut enc250 = Vec::new();
    rec250.encode(&mut enc250);
    if let Some(blk0) = holder.rec.sealed_block(0) {
        let ch = spool.append_seal(Some(blk0), &holder.rec.logical, &holder.rec.undo).unwrap();
        cords.record_spool_chunk("c43", ch.offset, ch.kind as u8, &ch.data).unwrap();
    }
    cords.ingest_for_test("c43", &holder.timed_live_frame(250, enc250));

    // Verify A (10), B (128), C (250) independently and combined archive across beat 240.
    let (_d10, f10, _) = seek_cord(&cords, "c43", Tick::from_beat(10).0).expect("seek 10");
    let (r10, _) = BeatRecord::decode(&f10, 0).unwrap();
    let t10 = render_single_kf(&r10, 6, 40);
    assert!(t10.contains("ALPHA_10") && !t10.contains("CORD_LIVE_888") && !t10.contains("OMEGA_250"), "beat 10: {t10:?}");

    let (_d250, f250, _) = seek_cord(&cords, "c43", Tick::from_beat(250).0).expect("seek 250");
    let (r250, _) = BeatRecord::decode(&f250, 0).unwrap();
    let t250 = render_single_kf(&r250, 6, 40);
    assert!(t250.contains("OMEGA_250") && t250.contains("CORD_LIVE_888") && t250.contains("ALPHA_10"), "beat 250: {t250:?}");

    let arch = cords.snapshot_archive("c43").expect("merged archive");
    assert_eq!(arch.blocks.len(), 2, "expected sealed block 0 + open block 1");
    assert_eq!(arch.blocks[0].block_index, 0);
    assert_eq!(arch.blocks[1].block_index, 1);
    assert_eq!(arch.total_beats, 251);
    let txt = cat_archive(&arch).unwrap();
    assert!(txt.contains("ALPHA_10") && txt.contains("CORD_LIVE_888") && txt.contains("OMEGA_250"));
    assert!(!search_archive(&arch, "CORD_LIVE_888").unwrap().is_empty());
    assert!(!search_archive(&arch, "OMEGA_250").unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn broker_tap_queue_limit_never_truncates_brackets_and_emits_backpressure() {
    use std::io::{Read, Write};
    let dir = temp_dir("tap41cap");
    let sock = dir.join("tap.sock");
    let tap = BrokerTap::open(&sock, 24, 80, true).unwrap();
    // Leave only 32 bytes free inside the 16 MiB BrokerTap action queue.
    assert!(tap.test_push_raw_input(vec![b'Q'; 16 * 1024 * 1024 - 32]));

    let mut sock_c = std::os::unix::net::UnixStream::connect(&sock).unwrap();
    sock_c.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    sock_c.write_all(&th::pinot::wire::encode_handshake(th::pinot::wire::caps::ROLE_CONTROL)).unwrap();
    sock_c.write_all(&WireFrame::UpPaste(vec![b'p'; 100]).encode()).unwrap();
    sock_c.flush().unwrap();

    // Expect DnEvent::InputBackpressure(u16::MAX) and zero partial paste bytes enqueued.
    let mut rx = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut saw_bp = false;
    let dl = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !saw_bp && std::time::Instant::now() < dl {
        match sock_c.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                rx.extend_from_slice(&tmp[..n]);
                while let Ok(Some((wf, used))) = WireFrame::decode(&rx) {
                    rx.drain(..used);
                    if matches!(wf, WireFrame::Event(th::pinot::wire::DnEvent::InputBackpressure(_))) {
                        saw_bp = true;
                    }
                }
            }
            Err(_) => break,
        }
    }
    assert!(saw_bp, "expected InputBackpressure event when queue full");
    let mut total = 0usize;
    while let Some(TapPeek::Input(chunk)) = tap.peek_action(1024 * 1024) {
        total += chunk.len();
        tap.consume_action(chunk.len());
    }
    assert_eq!(total, 16 * 1024 * 1024 - 32, "partial paste bytes leaked at queue cliff");

    drop(sock_c);
    drop(tap);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn broker_tap_wake_pipe_never_strands_concurrent_enqueues() {
    let dir = temp_dir("tap41wake");
    let sock = dir.join("tap.sock");
    let tap = std::sync::Arc::new(BrokerTap::open(&sock, 24, 80, true).unwrap());
    let prod_tap = std::sync::Arc::clone(&tap);
    let n = 1500usize;
    let prod = std::thread::spawn(move || {
        for i in 0..n {
            let b = (i & 0xff) as u8;
            while !prod_tap.test_push_raw_input(vec![b]) {
                std::thread::yield_now();
            }
            if i % 7 == 0 {
                std::thread::yield_now();
            }
        }
    });

    let mut got = Vec::with_capacity(n);
    while got.len() < n {
        while let Some(TapPeek::Input(chunk)) = tap.peek_action(256) {
            got.extend_from_slice(&chunk);
            tap.consume_action(chunk.len());
        }
        if got.len() >= n {
            break;
        }
        let mut pfd = libc::pollfd { fd: tap.action_fd(), events: libc::POLLIN, revents: 0 };
        let pr = unsafe { libc::poll(&mut pfd, 1, 500) };
        assert!(pr > 0, "wake pipe missed wakeup with {}/{n} bytes drained", got.len());
    }
    prod.join().unwrap();
    let want: Vec<u8> = (0..n).map(|i| (i & 0xff) as u8).collect();
    assert_eq!(got, want);
    drop(tap);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "web")]
fn render_single_kf(rec: &BeatRecord, rows: u16, cols: u16) -> String {
    let mut p = PinotPlayer::from_archive(th::pinot::archive::PinotArchive::new(rows, cols, Codec::Stored));
    p.apply_forward(rec).unwrap();
    let view = p.compose_native();
    let mut out = dump_screen_text(&view.screen, &p.glyphs);
    for l in p.line_overlay.values() {
        out.push('\n');
        out.push_str(&l.text);
    }
    out
}

#[cfg(feature = "web")]
#[test]
fn cord_registry_serves_history_slices_catchup_stream_and_kf_newcomers() {
    use th::pinot::wire::decode_history_slice;
    use th::pinot::wire_frag::WireReassembler;

    let dir = temp_dir("cord_catchup");
    let cords = CordRegistry::new(&dir);
    let (_tok, _spool_dir) = cords.register("c_sync", Some("tok-sync")).unwrap();
    let mut holder = HolderCore::new(6, 40, Codec::Stored, ());

    cords.ingest_for_test("c_sync", &WireFrame::Welcome(holder.welcome()));
    holder.on_pty_output("scroll_1\r\nscroll_2\r\n\x1b[?1049h★".as_bytes());
    let r0 = holder.try_commit_beat_at(0).unwrap();
    let mut b0 = Vec::new();
    r0.encode(&mut b0);
    cords.ingest_for_test("c_sync", &holder.timed_live_frame(0, b0));

    holder.on_pty_output("\x1b[1;2H⚡".as_bytes());
    let r1 = holder.try_commit_beat_at(80 * th::pinot::BEAT_NS).unwrap();
    let mut b1 = Vec::new();
    r1.encode(&mut b1);
    cords.ingest_for_test("c_sync", &holder.timed_live_frame(80, b1));

    // Verify local history_slice serves full scrollback lines.
    let (has_lines, hbytes) = cords.history_slice("c_sync", 0, 512).expect("history slice");
    assert!(has_lines);
    let (_slot, start, _osc8, lines) = decode_history_slice(&hbytes).unwrap();
    assert_eq!(start, 0);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].text, "scroll_1");
    assert_eq!(lines[1].text, "scroll_2");

    // Verify merged archive rebuilds kf_newcomers and Zstd round-trips cleanly.
    let mut arch = cords.snapshot_archive("c_sync").expect("snapshot");
    assert_eq!(arch.kf_newcomers, vec![vec!["⚡".to_string()]]);
    arch.codec = Codec::Zstd;
    let zbytes = arch.encode().unwrap();
    let decoded = th::pinot::archive::PinotArchive::decode(&zbytes).unwrap();
    assert_eq!(decoded.codec, Codec::Zstd);
    assert_eq!(decoded.kf_newcomers, vec![vec!["⚡".to_string()]]);

    // Verify catchup_packets emits Welcome + historical TimedFrames + LiveResync.
    let pkts = cords.catchup_packets("c_sync").expect("catchup packets");
    let mut raw: Vec<u8> = pkts.into_iter().flatten().collect();
    let mut reasm = WireReassembler::new();
    let mut frames = Vec::new();
    while let Some(wf) = reasm.decode_next(&mut raw).unwrap() {
        frames.push(wf);
    }
    assert!(frames.iter().filter(|f| matches!(f, WireFrame::TimedFrame { kind: TimedFrameKind::Live, .. })).count() >= 2);
    assert!(matches!(frames.last(), Some(WireFrame::TimedFrame { kind: TimedFrameKind::LiveResync, .. })));

    let _ = std::fs::remove_dir_all(&dir);
}
