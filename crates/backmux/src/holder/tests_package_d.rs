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
    use th::pinot::layers::{spatial_flags, SpatialState, NUM_LAYERS};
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
    let cells = usize::from(dim) * usize::from(dim);
    let mut rec = PinotRecorder::new(dim, dim, Codec::Stored);
    let mut sp = SpatialState::new(dim, dim);
    sp.resize_spatial(dim, dim, dim, spatial_flags::ALT_SCREEN);
    for (l, layer) in sp.grid.layers.iter_mut().enumerate().take(NUM_LAYERS) {
        let mut plane = vec![0u8; cells];
        for (i, b) in plane.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(19) ^ (l * 29 + i / 11)) & 0xff) as u8;
            if *b == 0 {
                *b = 3;
            }
        }
        layer.planes.push(plane);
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
