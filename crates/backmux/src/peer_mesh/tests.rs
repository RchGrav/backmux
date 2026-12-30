//! Comprehensive unit & integration tests for Phase 2 peer mesh (`BM-50`).
use super::handshake::{respond_handshake, InitiatorState};
use super::identity::{verify_rotation_proof, NodeIdentity};
use super::mux::{spawn_mux, MUX_QUEUE_CAP};
use super::relay::serve_incoming_mux;
use super::roster::{
    PeerCapabilities, PeerRoster, TlsTrustPolicy, TrustedPeer,
};
use super::transport_ssh::{handle_ssh_exchange, read_lp_frame, sign_exchange_card, write_lp_frame};
use super::transport_wss::{connect_peer, PeerDialMode};
use super::now_ms;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;
use tempfile::TempDir;
use tokio::sync::mpsc;

fn make_peer_entry(id: &NodeIdentity, caps: PeerCapabilities) -> TrustedPeer {
    TrustedPeer {
        alias: id.alias.clone(),
        node_id: id.node_id.clone(),
        public_key_b64: id.public_key_b64.clone(),
        key_epoch: id.key_epoch,
        capabilities: caps,
        ssh_target: None,
        remote_cwd: None,
        wss_url: None,
        tls_trust: TlsTrustPolicy::default(),
        added_ms: now_ms(),
        last_seen_ms: now_ms(),
    }
}

#[test]
fn identity_persistence_permissions_and_rotation() {
    let dir = TempDir::new().unwrap();
    let mut id = NodeIdentity::load_or_create(dir.path()).unwrap();
    id.set_alias("wsl-node").unwrap();
    id.save(dir.path()).unwrap();

    let meta = std::fs::metadata(NodeIdentity::identity_path(dir.path())).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);

    let reloaded = NodeIdentity::load(dir.path()).unwrap();
    assert_eq!(reloaded.node_id, id.node_id);
    assert_eq!(reloaded.alias, "wsl-node");
    assert_eq!(reloaded.key_epoch, 1);

    let old_id = id.node_id.clone();
    let proof = id.rotate(now_ms()).unwrap();
    assert_eq!(proof.old_node_id, old_id);
    assert_eq!(proof.new_node_id, id.node_id);
    assert_eq!(proof.key_epoch, 2);
    verify_rotation_proof(&proof).unwrap();

    // Tampering with rotation proof must fail verification.
    let mut forged = proof.clone();
    forged.key_epoch = 3;
    assert!(verify_rotation_proof(&forged).is_err());

    // Roster upgrades trusted peer automatically upon verified rotation.
    let mut roster = PeerRoster::default();
    let mut old_entry = make_peer_entry(&reloaded, PeerCapabilities::default_member());
    old_entry.node_id = old_id;
    old_entry.public_key_b64 = proof.old_public_key_b64.clone();
    roster.upsert_trusted(old_entry).unwrap();
    roster.apply_verified_rotation(&proof).unwrap();
    assert_eq!(roster.trusted_peers[0].node_id, id.node_id);
    assert_eq!(roster.trusted_peers[0].key_epoch, 2);
}

#[test]
fn handshake_spki_binding_rotation_revocation_and_aead_replay() {
    let mut alice = NodeIdentity::generate("alice", now_ms()).unwrap();
    let bob = NodeIdentity::generate("bob", now_ms()).unwrap();
    let mallory = NodeIdentity::generate("mallory", now_ms()).unwrap();

    let mut alice_roster = PeerRoster::default();
    let mut bob_roster = PeerRoster::default();
    alice_roster
        .upsert_trusted(make_peer_entry(&bob, PeerCapabilities::full_operator()))
        .unwrap();
    bob_roster
        .upsert_trusted(make_peer_entry(&alice, PeerCapabilities::default_member()))
        .unwrap();

    let good_spki = [0x42u8; 32];
    let bad_spki = [0x99u8; 32];

    // Unknown peer rejected.
    let (_, mal_ch) = InitiatorState::start(&mallory, &bob.node_id, Some(good_spki)).unwrap();
    assert!(respond_handshake(&bob, &mut bob_roster, &mal_ch, Some(good_spki)).is_err());

    // SPKI mismatch rejected.
    let (_, ch_bad_spki) = InitiatorState::start(&alice, &bob.node_id, Some(bad_spki)).unwrap();
    assert!(respond_handshake(&bob, &mut bob_roster, &ch_bad_spki, Some(good_spki)).is_err());

    // Alice rotates her key; handshake upgrades Bob's roster transparently.
    alice.rotate(now_ms()).unwrap();
    let (init, ch) = InitiatorState::start(&alice, &bob.node_id, Some(good_spki)).unwrap();
    let (sh, mut srv_cipher, srv_info) =
        respond_handshake(&bob, &mut bob_roster, &ch, Some(good_spki)).unwrap();
    assert!(srv_info.rotation_applied);
    assert_eq!(srv_info.peer_node_id, alice.node_id);
    assert!(!srv_info.granted_capabilities.shell_control);

    let (mut cli_cipher, cli_info) = init.finish(&mut alice_roster, &sh).unwrap();
    assert_eq!(cli_info.peer_node_id, bob.node_id);

    // AEAD round-trip + tamper + replay/reorder rejection.
    let pkt0 = cli_cipher.seal(1, 0, 7, b"secret-msg").unwrap();
    let (ch0, _f0, sid0, pt0) = srv_cipher.open(&pkt0).unwrap();
    assert_eq!((ch0, sid0, pt0.as_slice()), (1, 7, b"secret-msg".as_slice()));
    // Replaying pkt0 must fail.
    assert!(srv_cipher.open(&pkt0).is_err());
    // Tampering with ciphertext must fail.
    let mut pkt1 = cli_cipher.seal(1, 0, 9, b"next").unwrap();
    let last = pkt1.len() - 1;
    pkt1[last] ^= 0x01;
    assert!(srv_cipher.open(&pkt1).is_err());

    // Revoking Alice causes immediate rejection.
    bob_roster.revoke_peer(&alice.node_id, "compromised", now_ms()).unwrap();
    let (_, ch_rev) = InitiatorState::start(&alice, &bob.node_id, Some(good_spki)).unwrap();
    assert!(respond_handshake(&bob, &mut bob_roster, &ch_rev, Some(good_spki)).is_err());
}

#[test]
fn ssh_exchange_card_round_trip() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let id_a = NodeIdentity::load_or_create(dir_a.path()).unwrap();
    let id_b = NodeIdentity::load_or_create(dir_b.path()).unwrap();
    let card_a = sign_exchange_card(
        &id_a,
        PeerCapabilities::full_operator(),
        Some("wss://127.0.0.1:9443/ws/peer".into()),
        None,
    )
    .unwrap();
    let reply_b = handle_ssh_exchange(dir_b.path(), &card_a, None).unwrap();
    assert_eq!(reply_b.node_id, id_b.node_id);
    let roster_b = PeerRoster::load(dir_b.path()).unwrap();
    assert_eq!(roster_b.trusted_peers.len(), 1);
    assert_eq!(roster_b.trusted_peers[0].node_id, id_a.node_id);
}

#[cfg(feature = "web")]
#[tokio::test]
async fn real_tls_invite_tofu_mux_caps_and_oauth_callback_relay() {
    use super::hex_encode;
    use super::relay::PortRelayHandle;
    use super::roster::{ApprovedJoinCard, InviteBundle};
    use super::transport_wss::{claim_approved_join, connect_wss_mux, extract_der_spki_sha256, join_over_https};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::sync::watch;
    use crate::web::api::{build_app_router, WebState};
    use crate::web::auth::AuthStore;
    use crate::web::auth_config::{TlsProvenance, TlsProvenanceCell};
    use crate::web::events::EventHub;
    use crate::web::lan_ca::issue_lan_server_pem;
    use crate::web::server_loops::{serve_tls_loop, LoopGate};
    use crate::web::state::{StatusTracker, WebStatusFile};
    use crate::web::tls_resolver::{
        build_server_config, load_certified_key_from_pem, DynamicCertResolver,
    };
    use tokio_rustls::TlsAcceptor;

    let srv_store = TempDir::new().unwrap();
    let cli_store = TempDir::new().unwrap();
    let tofu_store = TempDir::new().unwrap();

    let mut srv_id = NodeIdentity::load_or_create(srv_store.path()).unwrap();
    srv_id.set_alias("hub").unwrap();
    srv_id.save(srv_store.path()).unwrap();
    let mut cli_id = NodeIdentity::load_or_create(cli_store.path()).unwrap();
    cli_id.set_alias("laptop").unwrap();
    cli_id.save(cli_store.path()).unwrap();
    let mut tofu_id = NodeIdentity::load_or_create(tofu_store.path()).unwrap();
    tofu_id.set_alias("pi").unwrap();
    tofu_id.save(tofu_store.path()).unwrap();

    let (cert_pem, key_pem) =
        issue_lan_server_pem(srv_store.path(), &["127.0.0.1".into(), "localhost".into()]).unwrap();
    let lan_ca_pem =
        std::fs::read_to_string(srv_store.path().join("web").join("lan_ca.crt")).unwrap();
    let loaded = load_certified_key_from_pem(cert_pem.as_bytes(), key_pem.as_bytes()).unwrap();
    let leaf_spki = extract_der_spki_sha256(loaded.key.cert[0].as_ref()).unwrap();
    let spki_hex = hex_encode(&leaf_spki);

    let resolver = Arc::new(DynamicCertResolver::new());
    resolver.set_ip_fallback(Some(Arc::clone(&loaded.key)));
    resolver.set_fqdn_certs(&loaded.dns_names, Arc::clone(&loaded.key));

    let (auth, _, _) = AuthStore::load_or_create(srv_store.path(), None, None).unwrap();
    let events = EventHub::new();
    let tracker = StatusTracker::new(srv_store.path(), WebStatusFile::default());
    let acme_renew = Arc::new(tokio::sync::Notify::new());
    let tls_prov = TlsProvenanceCell::new(TlsProvenance::LanCaOrSelfSigned);
    let state = WebState::new(
        srv_store.path().to_path_buf(),
        srv_store.path().to_path_buf(),
        auth,
        events,
        true,
        vec![],
        true,
        tracker,
        acme_renew,
    )
    .with_listener_policy(true, false, vec!["localhost".into()], tls_prov.clone(), None);
    let app = build_app_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (sd_tx, sd_rx) = watch::channel(false);
    let gate = LoopGate {
        listener_is_loopback: true,
        proxy_protocol: false,
        trusted_proxies: Arc::from([]),
        tls_provenance: tls_prov,
        tls_resolver: Some(Arc::clone(&resolver)),
    };
    let acceptor = TlsAcceptor::from(build_server_config(resolver));
    let srv_task = tokio::spawn(async move {
        let _ = serve_tls_loop(listener, acceptor, app, gate, sd_rx).await;
    });

    let base_url = format!("https://127.0.0.1:{}", addr.port());

    // 1. Mint a single-use invite WITHOUT shell_control, encode bmjoin1 bundle, and join.
    let (_inv, tok) = PeerRoster::with_lock(srv_store.path(), |r| {
        Ok((
            r.mint_invite(PeerCapabilities::default_member(), 300, Some("laptop".into()), now_ms())?,
            true,
        ))
    })
    .unwrap();
    let bundle = InviteBundle {
        url: base_url.clone(),
        server_node_id: srv_id.node_id.clone(),
        server_alias: srv_id.alias.clone(),
        server_public_key_b64: srv_id.public_key_b64.clone(),
        token: tok,
        tls_spki_sha256: Some(spki_hex.clone()),
        lan_ca_pem: Some(lan_ca_pem.clone()),
        expires_ms: now_ms() + 300_000,
    }
    .encode()
    .unwrap();

    let joined = join_over_https(
        cli_store.path(),
        &bundle,
        None,
        None,
        false,
        None,
        PeerCapabilities::full_operator(),
    )
    .await
    .unwrap();
    assert_eq!(joined["status"], "approved");

    // Replaying the spent invite bundle MUST fail.
    let replay = join_over_https(
        tofu_store.path(),
        &bundle,
        None,
        None,
        false,
        None,
        PeerCapabilities::default_member(),
    )
    .await;
    assert!(replay.is_err());

    // 2. TOFU pending join -> operator approves with shell_control -> requester claims!
    let pend = join_over_https(
        tofu_store.path(),
        &base_url,
        None,
        Some(lan_ca_pem.clone()),
        false,
        None,
        PeerCapabilities::full_operator(),
    )
    .await
    .unwrap();
    assert_eq!(pend["status"], "pending_approval");
    let req_id = pend["request_id"].as_str().unwrap().to_string();
    let local_card = ApprovedJoinCard {
        node_id: srv_id.node_id.clone(),
        alias: srv_id.alias.clone(),
        public_key_b64: srv_id.public_key_b64.clone(),
        key_epoch: srv_id.key_epoch,
        capabilities: PeerCapabilities::full_operator(),
        wss_url: Some(format!("wss://127.0.0.1:{}/ws/peer", addr.port())),
        lan_ca_pem: Some(lan_ca_pem.clone()),
        tls_spki_sha256: Some(spki_hex.clone()),
    };
    PeerRoster::with_lock(srv_store.path(), |r| {
        r.approve_pending(&req_id, Some(PeerCapabilities::full_operator()), local_card, now_ms())?;
        Ok(((), true))
    })
    .unwrap();
    let claimed = claim_approved_join(
        tofu_store.path(),
        &base_url,
        &req_id,
        Some(lan_ca_pem.clone()),
        Some(spki_hex.clone()),
    )
    .await
    .unwrap();
    assert_eq!(claimed["status"], "approved");

    // 3. Connect `laptop` (NO shell_control) over real TLS /ws/peer: ping, rpc, msg, shell denied, tunnel OK!
    let peer_for_laptop = PeerRoster::load(cli_store.path()).unwrap().trusted_peers[0].clone();
    let (mux_lap, lap_task) = connect_wss_mux(cli_store.path(), &peer_for_laptop).await.unwrap();
    let _rtt = mux_lap.ping(Duration::from_secs(5)).await.unwrap();
    let info = mux_lap.rpc("peer.info", serde_json::json!({}), Duration::from_secs(5)).await.unwrap();
    assert_eq!(info["node_id"], srv_id.node_id);

    let msg_rcpt = mux_lap
        .send_msg("chat", "laptop", "hello-from-laptop", Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(msg_rcpt["delivered"], true);
    let chat_log = std::fs::read_to_string(srv_store.path().join("chat/chat.log")).unwrap();
    assert!(chat_log.contains(&hex_encode(b"hello-from-laptop")));

    // A named target must never fall back to a successful log append.
    for target in ["nobody", "other@machine", "../outside"] {
        let rejected = mux_lap
            .send_msg(target, "laptop", "not-delivered", Duration::from_secs(5))
            .await;
        assert!(rejected.is_err(), "{target}: {rejected:?}");
    }
    assert!(!srv_store.path().join("chat/nobody.log").exists());
    assert!(mux_lap.send_msg("chat", "other@node", "bad-sender", Duration::from_secs(5)).await.is_err());

    // Shell must be DENIED because invite omitted shell_control.
    let denied = mux_lap
        .exec_shell(&["echo".into(), "nope".into()], None, None, Duration::from_secs(5))
        .await;
    assert!(denied.unwrap_err().contains("capability_denied"));

    // Dynamic localhost HTTP OAuth callback relay over /ws/peer.
    let cb_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let cb_port = cb_listener.local_addr().unwrap().port();
    let cb_task = tokio::spawn(async move {
        let (mut sock, _) = cb_listener.accept().await.unwrap();
        let mut buf = [0u8; 512];
        let n = sock.read(&mut buf).await.unwrap();
        let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
        assert!(req_text.contains("GET /oauth/callback?code=abc123"));
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await
            .unwrap();
    });
    let relay = PortRelayHandle::bind_loopback(mux_lap.clone(), 0, cb_port).await.unwrap();
    let mut local_client = tokio::net::TcpStream::connect(relay.local_addr()).await.unwrap();
    local_client
        .write_all(b"GET /oauth/callback?code=abc123 HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
        .await
        .unwrap();
    let mut resp_buf = [0u8; 128];
    let n = local_client.read(&mut resp_buf).await.unwrap();
    assert!(String::from_utf8_lossy(&resp_buf[..n]).ends_with("ok"));
    relay.stop().await;
    cb_task.await.unwrap();
    mux_lap.shutdown();
    let _ = lap_task.await;

    // 4. Connect `pi` (HAS shell_control) over /ws/peer and verify shell executes cleanly.
    let (mux_pi, transport, pi_task) =
        connect_peer(tofu_store.path(), "hub", PeerDialMode::Auto).await.unwrap();
    assert_eq!(transport, "wss");
    let out = mux_pi
        .exec_shell(&["sh".into(), "-c".into(), "printf ok-shell".into()], None, None, Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(out.exit_code, 0);
    assert_eq!(out.stdout, "ok-shell");
    mux_pi.shutdown();
    let _ = pi_task.await;

    let _ = sd_tx.send(true);
    let _ = srv_task.await;
}

#[tokio::test]
async fn lp_stdio_mux_and_round_trip() {
    let srv_store = TempDir::new().unwrap();
    let cli_store = TempDir::new().unwrap();
    let srv_id = NodeIdentity::load_or_create(srv_store.path()).unwrap();
    let cli_id = NodeIdentity::load_or_create(cli_store.path()).unwrap();
    PeerRoster::with_lock(srv_store.path(), |r| {
        r.upsert_trusted(make_peer_entry(&cli_id, PeerCapabilities::full_operator()))?;
        Ok(((), true))
    })
    .unwrap();
    PeerRoster::with_lock(cli_store.path(), |r| {
        r.upsert_trusted(make_peer_entry(&srv_id, PeerCapabilities::full_operator()))?;
        Ok(((), true))
    })
    .unwrap();

    // Perform handshake over in-memory length-prefixed buffers.
    let (init, ch) = InitiatorState::start(&cli_id, &srv_id.node_id, None).unwrap();
    let mut wire = Vec::new();
    write_lp_frame(&mut wire, &ch).unwrap();
    let got_ch = read_lp_frame(&mut wire.as_slice()).unwrap().unwrap();
    let (sh, srv_cipher, srv_info) = PeerRoster::with_lock(srv_store.path(), |r| {
        Ok((respond_handshake(&srv_id, r, &got_ch, None)?, true))
    })
    .unwrap();
    let (cli_cipher, cli_info) = PeerRoster::with_lock(cli_store.path(), |r| {
        Ok((init.finish(r, &sh)?, true))
    })
    .unwrap();

    let (c2s_tx, c2s_rx) = mpsc::channel(MUX_QUEUE_CAP);
    let (s2c_tx, s2c_rx) = mpsc::channel(MUX_QUEUE_CAP);
    let (srv_mux, srv_in, srv_task) = spawn_mux(srv_cipher, srv_info, true, s2c_tx, c2s_rx);
    let (cli_mux, _cli_in, cli_task) = spawn_mux(cli_cipher, cli_info, false, c2s_tx, s2c_rx);
    let srv_dir = srv_store.path().to_path_buf();
    let srv_disp = tokio::spawn(async move {
        serve_incoming_mux(srv_mux, srv_in, srv_dir, None).await;
    });
    let _rtt = cli_mux.ping(Duration::from_secs(5)).await.unwrap();
    cli_mux.shutdown();
    let _ = cli_task.await;
    let _ = srv_task.await;
    let _ = srv_disp.await;
}

#[tokio::test]
async fn auto_dial_falls_back_from_dead_wss_to_ssh_diagnostic() {
    let dir = TempDir::new().unwrap();
    let peer_id = NodeIdentity::generate("failover", now_ms()).unwrap();
    let mut entry = make_peer_entry(&peer_id, PeerCapabilities::default_member());
    entry.wss_url = Some("wss://127.0.0.1:1/ws/peer".into());
    entry.ssh_target = Some("invalid-host.invalid".into());
    PeerRoster::with_lock(dir.path(), |r| {
        r.upsert_trusted(entry)?;
        Ok(((), true))
    })
    .unwrap();
    let err = match connect_peer(dir.path(), "failover", PeerDialMode::Auto).await {
        Err(e) => e,
        Ok(_) => panic!("expected failover dial error against dead loopback/invalid ssh"),
    };
    assert!(err.contains("wss:") && err.contains("ssh:"), "unexpected err: {err}");
}

#[test]
fn upsert_trusted_preserves_lan_wss_url_against_loopback_overwrite() {
    use super::roster::is_loopback_ws_url;
    assert!(is_loopback_ws_url("wss://127.0.0.1:18443/ws/peer"));
    assert!(is_loopback_ws_url("https://localhost:8443"));
    assert!(is_loopback_ws_url("wss://[::1]:18443/ws/peer"));
    assert!(is_loopback_ws_url("wss://0.0.0.0:18443/ws/peer"));
    assert!(!is_loopback_ws_url("wss://192.168.72.91:18443/ws/peer"));
    assert!(!is_loopback_ws_url("https://mac.example.com/ws/peer"));

    let mut roster = PeerRoster::default();
    let peer_id = NodeIdentity::generate("mac", now_ms()).unwrap();
    let mut lan = make_peer_entry(&peer_id, PeerCapabilities::default_member());
    lan.wss_url = Some("wss://192.168.72.91:18443/ws/peer".into());
    roster.upsert_trusted(lan).unwrap();

    let mut loopback = make_peer_entry(&peer_id, PeerCapabilities::default_member());
    loopback.wss_url = Some("wss://127.0.0.1:18443/ws/peer".into());
    roster.upsert_trusted(loopback).unwrap();
    assert_eq!(
        roster.resolve_trusted("mac").unwrap().wss_url.as_deref(),
        Some("wss://192.168.72.91:18443/ws/peer")
    );

    let mut updated = make_peer_entry(&peer_id, PeerCapabilities::default_member());
    updated.wss_url = Some("wss://192.168.72.91:19443/ws/peer".into());
    roster.upsert_trusted(updated).unwrap();
    assert_eq!(
        roster.resolve_trusted("mac").unwrap().wss_url.as_deref(),
        Some("wss://192.168.72.91:19443/ws/peer")
    );
}
