//! Web server endpoints for Phase 2 peer mesh (`POST /api/peer/join`,
//! `GET /api/peer/join/{request_id}`, and `GET /ws/peer`).
use super::api::WebState;
use super::server_loops::TlsServerSpki;
use crate::peer_mesh::handshake::respond_handshake;
use crate::peer_mesh::identity::NodeIdentity;
use crate::peer_mesh::mux::{spawn_mux, MUX_QUEUE_CAP};
use crate::peer_mesh::relay::serve_incoming_mux;
use crate::peer_mesh::session_pool;
use crate::peer_mesh::roster::{
    ApprovedJoinCard, PeerRoster, PendingJoin, TlsTrustPolicy, TrustedPeer,
};
use crate::peer_mesh::transport_wss::{verify_https_join, HttpsJoinRequest};
use crate::peer_mesh::now_ms;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::mpsc;

pub fn local_server_card(state: &WebState, id: &NodeIdentity) -> ApprovedJoinCard {
    let lan_ca_pem = std::fs::read_to_string(state.store_dir.join("web").join("lan_ca.crt"))
        .ok()
        .filter(|s| s.contains("BEGIN CERTIFICATE"));
    ApprovedJoinCard {
        node_id: id.node_id.clone(),
        alias: id.alias.clone(),
        public_key_b64: id.public_key_b64.clone(),
        key_epoch: id.key_epoch,
        capabilities: crate::peer_mesh::PeerCapabilities::full_operator(),
        wss_url: {
            let snap = state.status.snapshot();
            snap.public_url
                .filter(|s| !s.is_empty())
                .or(snap.local_url)
                .map(|u| {
                    format!(
                        "{}/ws/peer",
                        u.replacen("https://", "wss://", 1)
                            .replacen("http://", "ws://", 1)
                            .trim_end_matches('/')
                    )
                })
        },
        lan_ca_pem,
        tls_spki_sha256: None,
    }
}

/// Handle `POST /api/peer/join`: single-use invite enrollment or `--tofu` pending queue.
pub async fn peer_join_handler(
    State(state): State<WebState>,
    tls_spki: Option<Extension<TlsServerSpki>>,
    Json(req): Json<HttpsJoinRequest>,
) -> Response {
    let store = state.store_dir.clone();
    let spki_hex = tls_spki.map(|e| e.0.hex());
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<(StatusCode, serde_json::Value), (StatusCode, String)> {
        verify_https_join(&req).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        let id = NodeIdentity::load_or_create(&store)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let mut server_card = local_server_card(&st, &id);
        server_card.tls_spki_sha256 = spki_hex;
        let now = now_ms();
        PeerRoster::with_lock(&store, |roster| {
            if roster.is_revoked(&req.node_id) || roster.is_revoked(&req.public_key_b64) {
                return Ok((
                    Err((StatusCode::FORBIDDEN, "peer identity is revoked".to_string())),
                    false,
                ));
            }
            if let Some(tok) = req.invite_token.as_deref().filter(|t| !t.trim().is_empty()) {
                let Some(inv) = roster.consume_invite(tok, now) else {
                    return Ok((
                        Err((StatusCode::FORBIDDEN, "invalid or expired invite token".to_string())),
                        true,
                    ));
                };
                let caps = req.requested_capabilities.intersect(inv.capabilities);
                let granted = if caps.todo_sync || caps.messaging || caps.shell_control {
                    caps
                } else {
                    inv.capabilities
                };
                let alias = inv.alias_hint.unwrap_or_else(|| req.alias.clone());
                let peer = TrustedPeer {
                    alias,
                    node_id: req.node_id.clone(),
                    public_key_b64: req.public_key_b64.clone(),
                    key_epoch: req.key_epoch,
                    capabilities: granted,
                    ssh_target: None,
                    remote_cwd: None,
                    wss_url: req.wss_url.clone(),
                    tls_trust: TlsTrustPolicy::default(),
                    added_ms: now,
                    last_seen_ms: now,
                };
                if let Err(e) = roster.upsert_trusted(peer) {
                    return Ok((Err((StatusCode::FORBIDDEN, e)), true));
                }
                server_card.capabilities = granted;
                return Ok((
                    Ok((
                        StatusCode::OK,
                        json!({
                            "status": "approved",
                            "server_card": server_card,
                        }),
                    )),
                    true,
                ));
            }
            let pending = PendingJoin {
                request_id: String::new(),
                node_id: req.node_id.clone(),
                alias: req.alias.clone(),
                public_key_b64: req.public_key_b64.clone(),
                key_epoch: req.key_epoch,
                requested_capabilities: req.requested_capabilities,
                wss_url: req.wss_url.clone(),
                requested_ms: now,
                sig_b64: req.sig_b64.clone(),
                approved_peer_card: None,
            };
            let stored = match roster.enqueue_pending_join(pending) {
                Ok(p) => p,
                Err(e) => return Ok((Err((StatusCode::TOO_MANY_REQUESTS, e)), false)),
            };
            Ok((
                Ok((
                    StatusCode::ACCEPTED,
                    json!({
                        "status": "pending_approval",
                        "request_id": stored.request_id,
                        "server_node_id": id.node_id,
                        "server_alias": id.alias,
                        "server_public_key_b64": id.public_key_b64,
                    }),
                )),
                true,
            ))
        })
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
    })
    .await;
    match res {
        Ok(Ok((code, body))) => (code, Json(body)).into_response(),
        Ok(Err((code, msg))) => (code, Json(json!({ "status": "error", "error": msg }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "status": "error", "error": format!("join worker failed: {e}") })),
        )
            .into_response(),
    }
}

/// Handle `GET /api/peer/join/{request_id}` so a pending requester can claim approval.
pub async fn peer_join_status_handler(
    State(state): State<WebState>,
    tls_spki: Option<Extension<TlsServerSpki>>,
    Path(request_id): Path<String>,
) -> Response {
    let store = state.store_dir.clone();
    let spki_hex = tls_spki.map(|e| e.0.hex());
    let res = tokio::task::spawn_blocking(move || {
        PeerRoster::with_lock(&store, |roster| {
            let needle = request_id.trim();
            let Some(idx) = roster.pending_joins.iter().position(|p| p.request_id == needle) else {
                return Ok(((StatusCode::NOT_FOUND, json!({ "status": "not_found" })), false));
            };
            if let Some(mut card) = roster.pending_joins[idx].approved_peer_card.clone() {
                if card.tls_spki_sha256.is_none() {
                    card.tls_spki_sha256 = spki_hex;
                }
                roster.pending_joins.remove(idx);
                return Ok((
                    (StatusCode::OK, json!({ "status": "approved", "server_card": card })),
                    true,
                ));
            }
            Ok((
                (StatusCode::ACCEPTED, json!({ "status": "pending_approval", "request_id": needle })),
                false,
            ))
        })
    })
    .await;
    match res {
        Ok(Ok((code, body))) => (code, Json(body)).into_response(),
        Ok(Err(e)) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

/// Handle `GET /ws/peer`: upgrade and enforce `BMPEER01` mutual authentication.
pub async fn peer_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<WebState>,
    tls_spki: Option<Extension<TlsServerSpki>>,
) -> Response {
    let expected_spki = tls_spki.map(|e| e.0.0);
    ws.on_upgrade(move |socket| handle_peer_ws(socket, state, expected_spki))
        .into_response()
}

async fn handle_peer_ws(
    mut socket: WebSocket,
    state: WebState,
    expected_spki: Option<[u8; 32]>,
) {
    let ch_bytes = loop {
        match socket.recv().await {
            Some(Ok(Message::Binary(bin))) => break bin.to_vec(),
            Some(Ok(Message::Ping(p))) => {
                let _ = socket.send(Message::Pong(p)).await;
            }
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
            _ => continue,
        }
    };
    let store = state.store_dir.clone();
    let hs = tokio::task::spawn_blocking(move || {
        let id = NodeIdentity::load_or_create(&store)?;
        PeerRoster::with_lock(&store, |roster| {
            let (sh, cipher, info) = respond_handshake(&id, roster, &ch_bytes, expected_spki)?;
            if let Some(p) = roster.resolve_trusted_mut(&info.peer_node_id) {
                p.last_seen_ms = now_ms();
            }
            Ok(((sh, cipher, info), true))
        })
    })
    .await;
    let Ok(Ok((sh_bytes, cipher, info))) = hs else {
        let reason = match hs {
            Ok(Err(e)) => e,
            _ => "peer handshake failed".into(),
        };
        let _ = socket
            .send(Message::Close(Some(CloseFrame {
                code: 1008,
                reason: reason.chars().take(120).collect::<String>().into(),
            })))
            .await;
        return;
    };
    if socket.send(Message::Binary(sh_bytes.into())).await.is_err() {
        return;
    }
    let (mut sink, mut stream) = socket.split();
    let (net_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let (in_tx, net_rx) = mpsc::channel::<Vec<u8>>(MUX_QUEUE_CAP);
    let writer = tokio::spawn(async move {
        while let Some(pkt) = out_rx.recv().await {
            if sink.send(Message::Binary(pkt.into())).await.is_err() {
                break;
            }
        }
        let _ = sink.send(Message::Close(None)).await;
    });
    let reader = tokio::spawn(async move {
        while let Some(Ok(msg)) = stream.next().await {
            match msg {
                Message::Binary(bin) => {
                    if in_tx.send(bin.to_vec()).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    });
    let (handle, in_rx, mux_task) = spawn_mux(cipher, info, true, net_tx, net_rx);
    let peer_node_id = handle.peer_node_id().to_string();
    session_pool::register_session(handle.clone());
    serve_incoming_mux(handle, in_rx, state.store_dir, Some(state.project_root)).await;
    session_pool::unregister_session(&peer_node_id);
    let _ = mux_task.await;
    reader.abort();
    writer.abort();
}
