//! Unit & integration tests for the unified `th::pinot` Backmux holder (`BM-30`).

#[path = "tests_package_d.rs"]
mod tests_package_d;
#[path = "tests_wave10.rs"]
mod tests_wave10;

use super::client::CordClient;
use super::hooks::{build_masker_from_pairs, make_wake_pipe, BackmuxHolderHooks, MetaStampConfig};
use super::wss_client::WsUrl;
#[cfg(feature = "web")]
use super::wss_client::{run_wss_holder, WssHolderConfig};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::mpsc;
use std::time::Duration;
#[cfg(feature = "web")]
use std::time::Instant;
use th::pinot::archive::PinotArchive;
use th::pinot::holder::{run_holder, HolderConfig, HolderReady};
use th::pinot::search_pinot::cat_archive;
use th::pinot::wire::caps;
#[cfg(feature = "web")]
use th::pinot::{spool::SpoolDir, wire::{DnEvent, WireFrame}};
use th::pinot::Codec;

static TEST_NOW_MS: AtomicI64 = AtomicI64::new(1000);
fn fake_clock() -> i64 {
    TEST_NOW_MS.load(Ordering::SeqCst)
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("bm30_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn ws_url_parses_plain_tls_and_ipv6() {
    let u1 = WsUrl::parse("ws://127.0.0.1:8080/ws/cord/abc?role=holder").unwrap();
    assert!(!u1.tls);
    assert_eq!(u1.host, "127.0.0.1");
    assert_eq!(u1.port, 8080);
    assert_eq!(u1.path_and_query, "/ws/cord/abc?role=holder");

    let u2 = WsUrl::parse("wss://hub.example.com/ws/cord/xyz").unwrap();
    assert!(u2.tls);
    assert_eq!(u2.host, "hub.example.com");
    assert_eq!(u2.port, 443);

    let u3 = WsUrl::parse("wss://[::1]:9443/ws/cord/v6").unwrap();
    assert!(u3.tls);
    assert_eq!(u3.host, "::1");
    assert_eq!(u3.port, 9443);
}

#[test]
fn hooks_mask_split_secrets_hold_while_typing_and_stamp_exit() {
    use th::pinot::hooks::HolderHooks;

    let dir = temp_dir("hooks");
    let meta_path = dir.join("exit.json");
    let secret = "SUPER_SECRET_TOKEN_987654321";
    let masker = build_masker_from_pairs(&[("API_KEY".into(), secret.into())])
        .unwrap()
        .unwrap();
    let (wake_rd, wake_wr) = make_wake_pipe().unwrap();
    let mut hooks = BackmuxHolderHooks::new(
        Some(masker),
        Some(MetaStampConfig {
            path: meta_path.clone(),
            session_id: "sess-alpha".into(),
        }),
    )
    .with_hold_ms(180_000)
    .with_wake_fd(wake_wr)
    .with_clock(fake_clock);

    // Split secret across two PTY chunks -> zero plaintext leaked.
    let p1 = hooks.filter_pty_output(b"token=SUPER_SECRET_").unwrap();
    let p2 = hooks.filter_pty_output(b"TOKEN_987654321!\r\n").unwrap();
    let tail = hooks.flush_masker_tail().unwrap_or_default();
    let combined = [p1, p2, tail].concat();
    let text = String::from_utf8_lossy(&combined);
    assert!(!text.contains(secret), "secret leaked: {text}");
    assert!(text.contains("[secret:API_KEY]"), "missing placeholder: {text}");

    // Idle-typing queue holds while partial line is active and wakes on enqueue.
    TEST_NOW_MS.store(10_000, Ordering::SeqCst);
    let tx = hooks.msg_sender();
    tx.enqueue(b"[msg] hello\n".to_vec());
    let mut wb = [0u8; 4];
    let wn = unsafe { libc::read(wake_rd, wb.as_mut_ptr().cast(), wb.len()) };
    assert!(wn >= 1, "expected wake pipe notification");

    hooks.on_user_input(b"partial line");
    assert!(hooks.is_typing_dirty());
    assert!(hooks.poll_queued_input().is_none(), "must hold while typing");

    // Plain CSI-u Enter clears dirty flag -> queued message delivers immediately.
    hooks.on_user_input(b"\x1b[13u");
    assert!(!hooks.is_typing_dirty());
    assert_eq!(hooks.poll_queued_input().as_deref(), Some(b"[msg] hello\n".as_slice()));

    // Exit stamp writes 0600 JSON atomically.
    hooks.on_child_exit(42);
    let raw = std::fs::read_to_string(&meta_path).unwrap();
    let val: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(val["session_id"], "sess-alpha");
    assert_eq!(val["exit_code"], 42);
    assert_eq!(val["tombstoned"], false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&meta_path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    unsafe {
        libc::close(wake_rd);
        libc::close(wake_wr);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unix_holder_masks_secrets_in_archive_and_handles_hung_child_signal() {
    let dir = temp_dir("unix_mask");
    let sock = dir.join("holder.sock");
    let secret = "MY_LIVE_SECRET_VALUE_ABCDEF";
    let masker = build_masker_from_pairs(&[("DB_PASS".into(), secret.into())])
        .unwrap()
        .unwrap();
    let hooks = BackmuxHolderHooks::new(Some(masker), None);
    let (tx, rx) = mpsc::channel::<HolderReady>();
    let cfg = HolderConfig {
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("echo PASS={secret}; sleep 60"),
        ],
        rows: 10,
        cols: 60,
        socket_path: Some(sock.clone()),
        ready_notify: Some(tx),
        codec: Codec::Stored,
        ..HolderConfig::default()
    };
    let handle = std::thread::spawn(move || run_holder(&cfg, hooks));
    let ready = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(ready.socket_ready);

    let mut client = CordClient::connect_unix(&sock, caps::ROLE_CONTROL).unwrap();
    assert!(client.wait_text("[secret:DB_PASS]", Duration::from_secs(5)).unwrap());
    assert!(!client.screenshot_text().contains(secret));

    // Out-of-band signal terminates the hung `sleep 60` cleanly.
    client.signal(libc::SIGTERM as u8).unwrap();
    let (code, rec) = handle.join().unwrap().unwrap();
    assert_ne!(code, 0);
    let dumped = cat_archive(&PinotArchive::decode(&rec.finish().encode().unwrap()).unwrap()).unwrap();
    assert!(dumped.contains("[secret:DB_PASS]"));
    assert!(!dumped.contains(secret));
    client.close();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "web")]
#[test]
fn bomgar_wss_holder_auth_disconnect_spool_ack_and_tombstone_reap() {
    use crate::web::api::{build_app_router, WebState};
    use crate::web::auth::AuthStore;
    use crate::web::events::EventHub;
    use crate::web::state::{StatusTracker, WebStatusFile};
    use crate::web::tls_resolver::ensure_ring_provider;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    ensure_ring_provider();
    let dir = temp_dir("wss_e2e");
    let cert_gen = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert_pem = cert_gen.cert.pem();
    let key_pem = cert_gen.signing_key.serialize_pem();
    let ca_path = dir.join("ca.pem");
    std::fs::write(&ca_path, &cert_pem).unwrap();

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .map(|c| c.unwrap())
        .collect();
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
    );
    let acceptor = TlsAcceptor::from(tls_cfg);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let (auth, _op, _vw) = AuthStore::load_or_create(&dir, None, None).unwrap();
    let events = EventHub::new();
    let status = StatusTracker::new(&dir, WebStatusFile::default());
    let acme_renew = Arc::new(tokio::sync::Notify::new());
    let state = WebState::new(
        dir.clone(),
        dir.clone(),
        auth,
        events,
        false,
        vec![],
        true,
        status,
        acme_renew,
    );
    let (tok, _) = state.cords.register("remote-1", None).unwrap();
    let cords_ref = Arc::clone(&state.cords);

    let (addr_tx, addr_rx) = mpsc::channel();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let app = build_app_router(state);
    let server_handle = rt.spawn(async move {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _ = addr_tx.send(addr);
        loop {
            tokio::select! {
                _ = &mut stop_rx => break,
                res = listener.accept() => {
                    let Ok((tcp, _)) = res else { break };
                    let acc = acceptor.clone();
                    let svc = app.clone();
                    tokio::spawn(async move {
                        let Ok(tls) = acc.accept(tcp).await else { return };
                        let io = hyper_util::rt::TokioIo::new(tls);
                        let hsvc = hyper_util::service::TowerToHyperService::new(svc);
                        let _ = hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new())
                            .serve_connection_with_upgrades(io, hsvc)
                            .await;
                    });
                }
            }
        }
    });
    let addr = addr_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // 1. Wrong bearer token MUST be rejected with HTTP 403 before WS upgrade.
    let bad_url = format!("wss://127.0.0.1:{}/ws/cord/remote-1?role=holder", addr.port());
    let bad_res = super::wss_client::WsConn::connect(&bad_url, "wrong-token", Some(&ca_path));
    assert!(matches!(bad_res, Err(super::wss_client::WsConnectError::AuthRejected(403))));

    // 2. Start outbound WSS holder with Vault masking + local spool + exit stamp.
    let spool_dir = dir.join("holder_spool");
    let meta_path = dir.join("holder_exit.json");
    let secret = "WSS_SECRET_999888777";
    let masker = build_masker_from_pairs(&[("WSS_TOK".into(), secret.into())]).unwrap();
    let hooks = BackmuxHolderHooks::new(
        masker,
        Some(MetaStampConfig {
            path: meta_path.clone(),
            session_id: "remote-1".into(),
        }),
    );
    let wcfg = WssHolderConfig {
        out_path: None,
        url: bad_url.clone(),
        token: tok.clone(),
        ca_cert: Some(ca_path.clone()),
        spool_dir: spool_dir.clone(),
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("echo WSS_OK={secret}; while IFS= read -r l; do echo GOT:$l; done"),
        ],
        rows: 12,
        cols: 60,
        codec: Codec::Stored,
    };
    let holder_thr = std::thread::spawn(move || run_wss_holder(&wcfg, hooks));

    // 3. Connect controller over WSS, verify masked live output & bidirectional input.
    let ctrl_url = format!("wss://127.0.0.1:{}/ws/cord/remote-1?role=controller", addr.port());
    let mut ctrl = CordClient::connect_ws(&ctrl_url, &tok, Some(&ca_path)).unwrap();
    assert!(ctrl.wait_text("[secret:WSS_TOK]", Duration::from_secs(5)).unwrap());
    assert!(!ctrl.screenshot_text().contains(secret));

    ctrl.send_text("HELLO_WSS\n").unwrap();
    assert!(ctrl.wait_text("GOT:HELLO_WSS", Duration::from_secs(5)).unwrap());

    // 4. Tombstone reap kills child immediately and stamps tombstoned=true.
    cords_ref.tombstone("remote-1").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_exit = false;
    while Instant::now() < deadline {
        if matches!(ctrl.recv_frame(Duration::from_millis(250)).unwrap(), Some(WireFrame::Event(DnEvent::ChildExit(_)))) {
            saw_exit = true;
            break;
        }
    }
    assert!(saw_exit || meta_path.exists());
    let code = holder_thr.join().unwrap().unwrap();
    assert_eq!(code, 143);
    let meta: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    assert_eq!(meta["tombstoned"], true);

    // 5. Verify SpoolDir prune semantics directly on an unacked spool.
    let mut sp = SpoolDir::open_or_create(&dir.join("ack_check"), 8, 40, Codec::Stored).unwrap();
    let c1 = sp.append_raw(th::pinot::spool::SpoolKind::BlockPnk2, vec![1, 2]).unwrap();
    let c2 = sp.append_raw(th::pinot::spool::SpoolKind::BlockPnk2, vec![3, 4]).unwrap();
    assert_eq!(sp.ack_durable(c1.offset).unwrap(), 1);
    assert_eq!(sp.pending_since(c1.offset).unwrap()[0].offset, c2.offset);

    ctrl.close();
    let _ = stop_tx.send(());
    let _ = rt.block_on(server_handle);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "web")]
#[test]
fn bomgar_wss_disconnect_spools_locally_and_flushes_on_reconnect_ack() {
    use crate::web::api::{build_app_router, WebState};
    use crate::web::auth::AuthStore;
    use crate::web::events::EventHub;
    use crate::web::state::{StatusTracker, WebStatusFile};
    use crate::web::tls_resolver::ensure_ring_provider;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use std::sync::Arc;
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    ensure_ring_provider();
    let dir = temp_dir("wss_reconn");
    let cert_gen = rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let cert_pem = cert_gen.cert.pem();
    let key_pem = cert_gen.signing_key.serialize_pem();
    let ca_path = dir.join("ca.pem");
    std::fs::write(&ca_path, &cert_pem).unwrap();

    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .map(|c| c.unwrap())
        .collect();
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
    );
    let acceptor = TlsAcceptor::from(tls_cfg);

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
    let (tok, hub_spool_dir) = state.cords.register("remote-reconn", None).unwrap();
    let cords_ref = Arc::clone(&state.cords);
    let app = build_app_router(state);

    // Reserve a loopback port and spawn each hub generation on its own Tokio runtime
    // so shutting down gen 1 aborts detached Axum `on_upgrade` WebSocket tasks too.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let spawn_hub = |app: axum::Router, acc: TlsAcceptor| {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel();
        let jh = rt.spawn(async move {
            let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
            let _ = ready_tx.send(());
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    res = listener.accept() => {
                        let Ok((tcp, _)) = res else { break };
                        let a = acc.clone();
                        let svc = app.clone();
                        tokio::spawn(async move {
                            let Ok(tls) = a.accept(tcp).await else { return };
                            let io = hyper_util::rt::TokioIo::new(tls);
                            let hsvc = hyper_util::service::TowerToHyperService::new(svc);
                            let _ = hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new())
                                .serve_connection_with_upgrades(io, hsvc)
                                .await;
                        });
                    }
                }
            }
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        (rt, stop_tx, jh)
    };

    let (rt1, stop1, jh1) = spawn_hub(app.clone(), acceptor.clone());
    let marker = dir.join("emit_offline");
    let spool_dir = dir.join("holder_spool");
    let url = format!("wss://127.0.0.1:{port}/ws/cord/remote-reconn?role=holder");
    let wcfg = WssHolderConfig {
        out_path: None,
        url: url.clone(),
        token: tok.clone(),
        ca_cert: Some(ca_path.clone()),
        spool_dir: spool_dir.clone(),
        command: vec![
            "/bin/sh".into(),
            "-c".into(),
            format!(
                "echo ONLINE_1; while [ ! -f '{}' ]; do sleep 0.05; done; echo OFFLINE_LINE_42; sleep 60",
                marker.display()
            ),
        ],
        rows: 12,
        cols: 60,
        codec: Codec::Stored,
    };
    let holder_thr = std::thread::spawn(move || run_wss_holder(&wcfg, BackmuxHolderHooks::new(None, None)));

    // Wait for initial connection, then shut down Hub gen 1's entire runtime.
    let ctrl_url = format!("wss://127.0.0.1:{port}/ws/cord/remote-reconn?role=controller");
    let mut ctrl = CordClient::connect_ws(&ctrl_url, &tok, Some(&ca_path)).unwrap();
    assert!(ctrl.wait_text("ONLINE_1", Duration::from_secs(5)).unwrap());
    ctrl.close();

    let _ = stop1.send(());
    let _ = rt1.block_on(jh1);
    rt1.shutdown_timeout(Duration::from_millis(100));

    // Emit offline output while hub is down and verify local spool captures it!
    std::fs::write(&marker, b"go").unwrap();
    let dl = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(sp) = SpoolDir::open_or_create(&spool_dir, 12, 60, Codec::Stored) {
            if sp.unacked_count() > 0 {
                break;
            }
        }
        assert!(Instant::now() < dl, "holder did not spool offline beat locally");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Restart Hub generation 2 on the SAME port sharing CordRegistry.
    let (rt2, stop2, jh2) = spawn_hub(app, acceptor);
    let dl2 = Instant::now() + Duration::from_secs(6);
    loop {
        let holder_unacked = SpoolDir::open_or_create(&spool_dir, 12, 60, Codec::Stored)
            .map(|s| s.unacked_count())
            .unwrap_or(1);
        let hub_text = SpoolDir::open_or_create(&hub_spool_dir, 12, 60, Codec::Stored)
            .ok()
            .and_then(|s| s.assemble_archive().ok())
            .and_then(|a| cat_archive(&a).ok())
            .unwrap_or_default();
        if holder_unacked == 0 && hub_text.contains("OFFLINE_LINE_42") {
            break;
        }
        assert!(
            Instant::now() < dl2,
            "reconnect flush/ACK incomplete: holder_unacked={holder_unacked}, hub_has_offline={}",
            hub_text.contains("OFFLINE_LINE_42")
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Cleanly reap child via tombstone.
    cords_ref.tombstone("remote-reconn").unwrap();
    let code = holder_thr.join().unwrap().unwrap();
    assert_eq!(code, 143);
    let _ = stop2.send(());
    let _ = rt2.block_on(jh2);
    rt2.shutdown_timeout(Duration::from_millis(100));
    let _ = std::fs::remove_dir_all(&dir);
}
