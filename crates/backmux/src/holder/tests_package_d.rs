//! Package D (`§10.1(4)`, `§11`) integration tests for `CordRegistry` & `CordClient`.

#[cfg(feature = "web")]
#[test]
fn cord_registry_handles_over_1mib_fragmented_spool_and_idempotent_lost_ack() {
    use crate::web::api::{build_app_router, WebState};
    use crate::web::auth::AuthStore;
    use crate::web::events::EventHub;
    use crate::web::state::{StatusTracker, WebStatusFile};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;
    use th::pinot::layers::{spatial_flags, SpatialState};
    use th::pinot::recorder::PinotRecorder;
    use th::pinot::spool::{SpoolDir, SpoolKind};
    use th::pinot::vt::PinotVt;
    use th::pinot::wire::WireFrame;
    use th::pinot::{Codec, MAX_WIRE_PAYLOAD};
    use tokio::net::TcpListener;

    let dir = std::env::temp_dir().join(format!("bm_pkgd_cord_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let (auth, _op, _vw) = AuthStore::load_or_create(&dir, None, None).unwrap();
    let state = WebState::new(
        dir.clone(),
        dir.clone(),
        auth,
        EventHub::new(),
        false,
        vec![],
        true,
        StatusTracker::new(&dir, WebStatusFile::default()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (tok, hub_spool_dir) = state.cords.register("pkgd-1", None).unwrap();
    let app = build_app_router(state);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (addr_tx, addr_rx) = mpsc::channel();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = rt.spawn(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _ = addr_tx.send(listener.local_addr().unwrap());
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = (&mut stop_rx).await;
            })
            .await
            .unwrap();
    });
    let addr = addr_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // Build >1 MiB SealGroup (512x512 6-plane non-zero grid) + a follow-up small seal.
    let dim = 512u16;
    let mut rec = PinotRecorder::new(dim, dim, Codec::Stored);
    let mut sp = SpatialState::new(dim, dim);
    sp.resize_spatial(dim, dim, dim, spatial_flags::ALT_SCREEN);
    for (i, cell) in sp.grid.data.iter_mut().enumerate() {
        for (l, b) in cell.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(19) ^ (l * 29 + i / 11)) & 0xff) as u32;
            if *b == 0 {
                *b = 3;
            }
        }
    }
    rec.spatial_curr = sp;
    rec.commit_beat(0).unwrap();
    let mut vt = PinotVt::new(dim, dim);
    vt.feed(&mut rec, b"pkgd-seal-two\r\n");
    rec.commit_beat(1).unwrap();
    let arch = rec.finish();

    let mut src = SpoolDir::open_or_create(&dir.join("src"), dim, dim, Codec::Stored).unwrap();
    let s1 = src.append_seal(Some(&arch.blocks[0]), &arch.logical, &arch.undo).unwrap();
    assert!(s1.data.len() > MAX_WIRE_PAYLOAD);

    let url = format!("ws://127.0.0.1:{}/ws/cord/pkgd-1?role=holder", addr.port());
    let mut holder_ws = crate::holder::wss_client::WsConn::connect(&url, &tok, None).unwrap();
    holder_ws.set_read_timeout(Some(Duration::from_secs(3))).unwrap();

    let wire1 = WireFrame::SpoolChunk {
        offset: s1.offset,
        kind: SpoolKind::SealGroup as u8,
        data: s1.data.clone(),
    };
    let mut tid = 1u32;
    let pkts = wire1.encode_packets(&mut tid);
    assert!(pkts.len() >= 2);
    for pkt in &pkts {
        holder_ws.send_binary(pkt).unwrap();
    }

    let ack1 = holder_ws.try_recv_binary().unwrap().expect("expected CTRL_SPOOL_ACK(1)");
    assert_eq!(WireFrame::decode(&ack1).unwrap().unwrap().0, WireFrame::CtrlSpoolAck(1));

    // Lost-ACK duplicate replay MUST be idempotent and re-ACK 1.
    for pkt in &pkts {
        holder_ws.send_binary(pkt).unwrap();
    }
    let ack_dup = holder_ws.try_recv_binary().unwrap().expect("expected duplicate CTRL_SPOOL_ACK(1)");
    assert_eq!(WireFrame::decode(&ack_dup).unwrap().unwrap().0, WireFrame::CtrlSpoolAck(1));

    let hub_sp = SpoolDir::open_or_create(&hub_spool_dir, dim, dim, Codec::Stored).unwrap();
    let reopened = hub_sp.assemble_archive().unwrap();
    assert_eq!(reopened.blocks.len(), 1);
    assert_eq!(reopened.blocks[0].encode(), arch.blocks[0].encode());

    holder_ws.send_close();
    let _ = stop_tx.send(());
    let _ = rt.block_on(srv);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "web")]
#[test]
fn wss_holder_releases_bare_clear_hold_mid_session_and_flushes_unclosed_sync_at_eof() {
    use crate::holder::client::CordClient;
    use crate::holder::hooks::BackmuxHolderHooks;
    use crate::holder::wss_client::{run_wss_holder, WssHolderConfig};
    use crate::web::api::{build_app_router, WebState};
    use crate::web::auth::AuthStore;
    use crate::web::events::EventHub;
    use crate::web::state::{StatusTracker, WebStatusFile};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};
    use th::pinot::player::PinotPlayer;
    use th::pinot::search_pinot::dump_screen_text;
    use th::pinot::spool::SpoolDir;
    use th::pinot::wire::WireFrame;
    use th::pinot::Codec;
    use tokio::net::TcpListener;

    let dir = std::env::temp_dir().join(format!("bm_wss_hold_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let (auth, _op, _vw) = AuthStore::load_or_create(&dir, None, None).unwrap();
    let state = WebState::new(
        dir.clone(),
        dir.clone(),
        auth,
        EventHub::new(),
        false,
        vec![],
        true,
        StatusTracker::new(&dir, WebStatusFile::default()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let (tok, hub_spool_dir) = state.cords.register("wss-hold-1", None).unwrap();
    let _cords_ref = Arc::clone(&state.cords);
    let app = build_app_router(state);

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let (addr_tx, addr_rx) = mpsc::channel();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let srv = rt.spawn(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _ = addr_tx.send(listener.local_addr().unwrap());
        axum::serve(listener, app)
            .with_graceful_shutdown(async move { let _ = (&mut stop_rx).await; })
            .await
            .unwrap();
    });
    let addr = addr_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // Child emits initial alt frame, blocks for line 1 then emits bare CSI 2 J mid-session,
    // blocks for line 2 then emits unclosed CSI ?2026h final frame right before exiting.
    let script = r"stty -echo; printf '\033[?1049h\033[1;1HSTART'; IFS= read -r _; printf '\033[2J'; IFS= read -r _; printf '\033[?2026h\033[1;1HSYNC_EOF'";
    let cfg = WssHolderConfig {
        out_path: Some(dir.join("session.pinot")),
        url: format!("ws://127.0.0.1:{}/ws/cord/wss-hold-1?role=holder", addr.port()),
        token: tok.clone(),
        ca_cert: None,
        spool_dir: dir.join("spool"),
        command: vec!["/bin/sh".into(), "-c".into(), script.into()],
        rows: 6,
        cols: 24,
        codec: Codec::Stored,
    };
    let hooks = BackmuxHolderHooks::new(None, None);
    let holder_thr = std::thread::spawn(move || run_wss_holder(&cfg, hooks));

    let ctrl_url = format!("ws://127.0.0.1:{}/ws/cord/wss-hold-1?role=controller", addr.port());
    let mut ctrl = CordClient::connect_ws(&ctrl_url, &tok, None).unwrap();

    let dl = Instant::now() + Duration::from_secs(5);
    while Instant::now() < dl && !ctrl.screenshot_text().contains("START") {
        let _ = ctrl.recv_frame(Duration::from_millis(200)).unwrap();
    }
    assert!(ctrl.screenshot_text().contains("START"), "expected initial START frame");

    // #38: seeking before first block over WSS must recover cleanly when returning live.
    ctrl.send(&WireFrame::CtrlSeek(0)).unwrap();
    ctrl.send(&WireFrame::CtrlLive).unwrap();
    let dl = Instant::now() + Duration::from_secs(5);
    while Instant::now() < dl && !ctrl.screenshot_text().contains("START") {
        let _ = ctrl.recv_frame(Duration::from_millis(200)).unwrap();
    }
    assert!(ctrl.screenshot_text().contains("START"), "expected START after seek(0)+live");

    // #39 part 1: mid-session bare CSI 2 J must release after 2 beats while child is alive.
    ctrl.send_text("1\n").unwrap();
    let dl = Instant::now() + Duration::from_secs(3);
    while Instant::now() < dl {
        let _ = ctrl.recv_frame(Duration::from_millis(200)).unwrap();
        let txt = ctrl.screenshot_text();
        if !txt.contains("START") && txt.trim().is_empty() {
            break;
        }
    }
    let cleared = ctrl.screenshot_text();
    assert!(!cleared.contains("START") && cleared.trim().is_empty(), "bare CSI 2 J must release mid-session over WSS, got {cleared:?}");
    assert!(ctrl.last_exit.is_none(), "child should still be alive after bare CSI 2 J release");

    // #39 part 2: unclosed ?2026h must flush at WSS EOF via core.vt.finish + spool durably.
    ctrl.send_text("2\n").unwrap();
    let mut saw_spool = false;
    let dl = Instant::now() + Duration::from_secs(5);
    while Instant::now() < dl {
        let frame = ctrl.recv_frame(Duration::from_millis(200)).unwrap();
        if matches!(frame, Some(WireFrame::SpoolChunk { .. })) {
            saw_spool = true;
        }
        if ctrl.screenshot_text().contains("SYNC_EOF") && ctrl.last_exit == Some(0) && saw_spool {
            break;
        }
    }
    assert!(ctrl.screenshot_text().contains("SYNC_EOF"), "unclosed ?2026h must flush at WSS EOF via core.vt.finish");
    assert_eq!(ctrl.last_exit, Some(0), "expected ChildExit(0)");
    assert!(saw_spool, "expected SpoolChunk broadcast after durable hub write");

    let rc = holder_thr.join().unwrap().expect("run_wss_holder");
    assert_eq!(rc, 0);

    let local = th::pinot::chunks::read_chunks(&dir.join("session.pinot")).unwrap();
    let mut reader = PinotPlayer::from_archive(local);
    reader.seek_beat(reader.archive.total_beats - 1).unwrap();
    assert!(dump_screen_text(&reader.spatial.grid, &reader.glyphs).contains("SYNC_EOF"));

    // #40: assembled archive reports version 5 and retains SYNC_EOF.
    let hub_sp = SpoolDir::open_or_create(&hub_spool_dir, 6, 24, Codec::Stored).unwrap();
    let arch = hub_sp.assemble_archive().expect("assemble hub wss archive");
    assert_eq!(arch.version, 5);
    assert!(!arch.blocks.is_empty());
    let mut p = PinotPlayer::from_archive(arch);
    let mut saw_sync_eof = false;
    for blk in p.archive.blocks.clone() {
        let base = u64::from(blk.block_index) * 240;
        for rec in &blk.records {
            let b = base + u64::from(rec.beat_in_block);
            p.seek_beat(b).unwrap();
            let txt = dump_screen_text(&p.spatial.grid, &p.glyphs);
            if txt.contains("SYNC_EOF") { saw_sync_eof = true; }
        }
    }
    assert!(saw_sync_eof, "hub archive must retain SYNC_EOF flushed at WSS EOF");

    ctrl.close();
    let _ = stop_tx.send(());
    let _ = rt.block_on(srv);
    let _ = std::fs::remove_dir_all(&dir);
}
