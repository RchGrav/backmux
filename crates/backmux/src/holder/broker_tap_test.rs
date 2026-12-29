use super::*;
#[cfg(test)]
#[test]
fn congested_timed_viewer_catches_up_without_dropping_a_partial_frame() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    let mut client = TapClient {
        stream,
        rx: vec![],
        tx: vec![1; MAX_CLIENT_TX_BYTES],
        reasm: WireReassembler::new(),
        client_caps: Some(caps::WANT_TIMED_FRAMES),
        scroll_up: 0,
        drag: MouseDragState::default(),
        frag_id: 1,
        detached: false,
        closed: false,
        resync: false,
    };
    let mut core = HolderCore::new(8, 40, Codec::Stored, ());
    let frame = core.timed_live_frame(1, vec![1]);
    for _ in 0..3 {
        client.queue_frame(&frame);
    }
    assert!(!client.closed);
    assert_eq!(client.tx, vec![1; MAX_CLIENT_TX_BYTES]);
    core.on_pty_output(b"caught up");
    core.try_commit_beat_at(BEAT_NS).unwrap();
    let expected = core.timed_resync_frame(TimedFrameKind::LiveResync).encode();
    let n = expected.len();
    let receive = std::thread::spawn(move || {
        let mut bytes = vec![0; MAX_CLIENT_TX_BYTES + n];
        peer.read_exact(&mut bytes).unwrap();
        bytes
    });
    client.flush_tx(&core);
    drop(client);
    let bytes = receive.join().unwrap();
    assert!(bytes[..MAX_CLIENT_TX_BYTES].iter().all(|&b| b == 1));
    assert_eq!(bytes[MAX_CLIENT_TX_BYTES..], expected);
}

fn has_chunk_files(root: &Path) -> bool {
    std::fs::read_dir(root)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .any(|d| std::fs::read_dir(d.path()).ok().is_some_and(|mut it| it.next().is_some()))
}

#[test]
fn observer_reads_and_seeks_produce_identical_pinot_archive() {
    use th::pinot::{chunks, player::PinotPlayer, wire::encode_handshake};
    let tmp = std::env::temp_dir().join(format!("bm-tap-inv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (sock_a, sock_b) = (tmp.join("a.pinot.sock"), tmp.join("b.pinot.sock"));
    let (root_a, root_b) = (tmp.join("a.pinot"), tmp.join("b.pinot"));
    let origin = 1_000_000_000u64;
    let tap_a = BrokerTap::open(&sock_a, 10, 40, true).unwrap();
    let tap_b = BrokerTap::open(&sock_b, 10, 40, true).unwrap();
    tap_a.start_recording(&root_a, origin).unwrap();
    tap_b.start_recording(&root_b, origin).unwrap();

    let mut obs = UnixStream::connect(&sock_b).unwrap();
    obs.set_nonblocking(true).unwrap();
    obs.write_all(&encode_handshake(caps::WANT_TIMED_FRAMES)).unwrap();
    let mut send_obs = |f: WireFrame| {
        let _ = obs.write_all(&f.encode());
    };

    let bursts: &[&[u8]] = &[
        b"line-1\r\nline-2\r\n\x1b[?1049h\x1b[H|",
        b"\x1b[H/",
        b"\x1b[H-",
        b"\x1b[H\\",
    ];
    for (i, b) in bursts.iter().enumerate() {
        tap_a.push_output(b);
        tap_b.push_output(b);
        send_obs(WireFrame::CtrlSeek(0));
        send_obs(WireFrame::CtrlHistory { thalt_slot: 0, before_line: 0, count: 16 });
        send_obs(WireFrame::CtrlLive);
        let _ = chunks::open(&root_b);
        if i == 0 {
            assert!(
                !has_chunk_files(&root_b),
                "observer seek/read must not commit an unfinished beat"
            );
        }
        std::thread::sleep(Duration::from_millis(85));
        if let Ok((ar, _)) = chunks::open(&root_b) {
            let mut pl = PinotPlayer::from_archive(ar);
            let _ = pl.seek_beat(0);
            let _ = pl.compose(40, 10);
        }
    }
    assert!(tap_a.push_exit(0));
    assert!(tap_b.push_exit(0));
    drop(obs);
    drop(tap_a);
    drop(tap_b);

    let ar_a = chunks::open(&root_a).unwrap().0;
    let ar_b = chunks::open(&root_b).unwrap().0;
    assert_eq!(ar_a.encode().unwrap(), ar_b.encode().unwrap());
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn mid_beat_resize_commits_on_natural_beat_boundary() {
    use th::pinot::{chunks, player::PinotPlayer, search_pinot::dump_view_text};
    let tmp = std::env::temp_dir().join(format!("bm-tap-rsz-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let sock = tmp.join("r.pinot.sock");
    let root = tmp.join("r.pinot");
    let tap = BrokerTap::open(&sock, 10, 40, true).unwrap();
    tap.start_recording(&root, 2_000_000_000u64).unwrap();
    tap.push_output(b"before-resize\r\n");
    tap.push_resize(12, 60);
    std::thread::sleep(Duration::from_millis(20));
    assert!(
        !has_chunk_files(&root),
        "mid-beat resize must not commit before the natural 62.5 ms beat deadline"
    );
    std::thread::sleep(Duration::from_millis(75));
    assert!(tap.push_exit(0));
    drop(tap);
    let ar = chunks::open(&root).unwrap().0;
    let mut pl = PinotPlayer::from_archive(ar);
    let last = pl.archive.total_beats;
    pl.seek_beat(last).unwrap();
    let view = pl.compose(60, 12);
    assert_eq!((pl.spatial.term_rows, pl.spatial.term_cols), (12, 60));
    assert!(dump_view_text(&view, &pl.glyphs).contains("before-resize"));
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn overlong_sun_path_binds_and_records_pinot_chunks_without_gap() {
    use th::pinot::{chunks, player::PinotPlayer, search_pinot::dump_view_text};
    let tmp = std::env::temp_dir().join(format!(
        "bm-tap-long-{}-{}",
        std::process::id(),
        "a".repeat(96)
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    let console = tmp.join("console");
    std::fs::create_dir_all(&console).unwrap();
    let sock = console.join("e4ae80222784.pinot.sock");
    assert!(
        sock.as_os_str().len() >= 120,
        "expected path > sun_path limit, got {}",
        sock.as_os_str().len()
    );
    let root = tmp.join("e4ae80222784.pinot");
    let tap = BrokerTap::open(&sock, 10, 40, true).unwrap();
    tap.start_recording(&root, 3_000_000_000u64).unwrap();
    let _obs = crate::util::sys::connect_unix_socket_io(&sock).unwrap();
    tap.push_output(b"mark-pmb\r\n");
    assert!(tap.push_exit(0));
    drop(_obs);
    drop(tap);
    let ar = chunks::open(&root).unwrap().0;
    let mut pl = PinotPlayer::from_archive(ar);
    pl.seek_beat(pl.archive.total_beats).unwrap();
    let view = pl.compose(40, 10);
    assert!(dump_view_text(&view, &pl.glyphs).contains("mark-pmb"));
    let _ = std::fs::remove_dir_all(&tmp);
}
