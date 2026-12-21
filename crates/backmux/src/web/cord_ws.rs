//! Hub-side Bomgar WebSocket cord relay (`/ws/cord/{session_id}`) with:
//!   - Constant-time SHA-256 bearer-token authentication (`403` before upgrade)
//!   - Durable controller-side `SpoolDir` persistence + monotonic `CTRL_SPOOL_ACK`
//!   - Anti-orphan `tombstoned` enforcement (`CTRL_TOMBSTONE_REAP` on reconnect)
//!   - Bidirectional `PNSTRM01` binary relay between holder & controllers
//!   - Bounded `MAX_CORDS = 256` session table

use super::api::WebState;
use super::auth::{check_same_origin, Role};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use th::pinot::spool::{SpoolDir, SpoolKind};
use th::pinot::wire::WireFrame;
use th::pinot::wire_frag::WireReassembler;
use th::pinot::Codec;
use tokio::sync::{broadcast, mpsc};

const MAX_CORDS: usize = 256;
const CTRL_BROADCAST_CAP: usize = 256;

struct CordEntry {
    token_hash: [u8; 32],
    tombstoned: bool,
    spool_dir: PathBuf,
    confirmed_offset: u64,
    holder_tx: Option<mpsc::UnboundedSender<Vec<u8>>>,
    ctrl_tx: broadcast::Sender<Vec<u8>>,
    boot_welcome: Vec<Vec<u8>>,
    boot_dict: Vec<Vec<u8>>,
    boot_frame: Vec<Vec<u8>>,
    boot_frag_id: u32,
}

/// Bounded registry of active and tombstoned remote/local `PNSTRM01` cords.
pub struct CordRegistry {
    base_dir: PathBuf,
    entries: Mutex<HashMap<String, CordEntry>>,
}

impl CordRegistry {
    pub fn new(store_dir: &FsPath) -> Arc<Self> {
        Arc::new(Self {
            base_dir: store_dir.join("cords"),
            entries: Mutex::new(HashMap::new()),
        })
    }

    pub fn base_dir(&self) -> &FsPath {
        &self.base_dir
    }

    pub fn valid_session_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    }

    pub fn register(&self, session_id: &str, token: Option<&str>) -> Result<(String, PathBuf), String> {
        if !Self::valid_session_id(session_id) {
            return Err("Invalid session_id (use 1..=64 ASCII alphanumeric, '_', or '-').".into());
        }
        let tok = match token.filter(|t| !t.trim().is_empty()) {
            Some(t) => t.trim().to_string(),
            None => {
                let mut raw = [0u8; 24];
                rand::thread_rng().fill_bytes(&mut raw);
                raw.iter().map(|b| format!("{b:02x}")).collect()
            }
        };
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if !map.contains_key(session_id) && map.len() >= MAX_CORDS {
            return Err(format!("Cord registry full (max {MAX_CORDS} sessions)."));
        }
        let spool_dir = self.base_dir.join(session_id);
        let (tx, _) = broadcast::channel(CTRL_BROADCAST_CAP);
        let entry = CordEntry {
            token_hash: sha256_bytes(tok.as_bytes()),
            tombstoned: false,
            spool_dir: spool_dir.clone(),
            confirmed_offset: 0,
            holder_tx: None,
            ctrl_tx: tx,
            boot_welcome: Vec::new(),
            boot_dict: Vec::new(),
            boot_frame: Vec::new(),
            boot_frag_id: 1,
        };
        map.insert(session_id.to_string(), entry);
        Ok((tok, spool_dir))
    }

    pub fn verify_token(&self, session_id: &str, candidate: &str) -> bool {
        let digest = sha256_bytes(candidate.trim().as_bytes());
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id)
            .is_some_and(|e| ct_eq(&e.token_hash, &digest))
    }

    pub fn is_tombstoned(&self, session_id: &str) -> bool {
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id).is_some_and(|e| e.tombstoned)
    }

    pub fn tombstone(&self, session_id: &str) -> Result<bool, String> {
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map
            .get_mut(session_id)
            .ok_or_else(|| format!("Unknown cord session '{session_id}'."))?;
        entry.tombstoned = true;
        let was_connected = if let Some(tx) = &entry.holder_tx {
            let _ = tx.send(WireFrame::CtrlTombstoneReap(1).encode());
            true
        } else {
            false
        };
        Ok(was_connected)
    }

    pub fn list(&self) -> Vec<Value> {
        let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let mut out: Vec<Value> = map
            .iter()
            .map(|(id, e)| {
                let chunks = SpoolDir::open_or_create(&e.spool_dir, 24, 80, Codec::Zstd)
                    .map(|s| s.chunk_count())
                    .unwrap_or(0);
                json!({
                    "session_id": id,
                    "connected": e.holder_tx.is_some(),
                    "tombstoned": e.tombstoned,
                    "confirmed_offset": e.confirmed_offset,
                    "spool_chunks": chunks,
                })
            })
            .collect();
        out.sort_by(|a, b| a["session_id"].as_str().cmp(&b["session_id"].as_str()));
        out
    }

    pub(crate) fn record_spool_chunk(&self, session_id: &str, offset: u64, kind: u8, data: &[u8]) -> Option<u64> {
        let sk = SpoolKind::from_u8(kind)?;
        SpoolDir::validate_chunk(sk, data).ok()?;
        let spool_dir = {
            let map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
            map.get(session_id)?.spool_dir.clone()
        };
        let mut sp = SpoolDir::open_or_create(&spool_dir, 24, 80, Codec::Zstd).ok()?;
        let confirmed = sp.store_contiguous(offset, sk, data).ok()?;
        let mut map = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(e) = map.get_mut(session_id) {
            if confirmed > e.confirmed_offset {
                e.confirmed_offset = confirmed;
            }
            return Some(e.confirmed_offset);
        }
        Some(confirmed)
    }
}

#[derive(Deserialize)]
pub struct CordWsQuery {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
}

fn extract_cord_token(headers: &HeaderMap, q: &CordWsQuery) -> Option<String> {
    if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(tok) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    q.token.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string)
}

pub async fn cord_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<WebState>,
    Path(session_id): Path<String>,
    Query(q): Query<CordWsQuery>,
    headers: HeaderMap,
) -> Response {
    if !CordRegistry::valid_session_id(&session_id) {
        return (StatusCode::BAD_REQUEST, "Invalid session_id.").into_response();
    }
    let is_holder = q.role.as_deref().unwrap_or("controller") == "holder";
    let token_ok = extract_cord_token(&headers, &q)
        .is_some_and(|t| state.cords.verify_token(&session_id, &t));
    if is_holder {
        if !token_ok {
            return (StatusCode::FORBIDDEN, "Invalid holder cord token.").into_response();
        }
    } else {
        if !check_same_origin(&headers) {
            return (StatusCode::FORBIDDEN, "Cross-origin WebSocket rejected.").into_response();
        }
        let op_cookie = state.auth.session_role(&headers) == Some(Role::Operator);
        if !token_ok && !op_cookie {
            return (StatusCode::FORBIDDEN, "Invalid controller cord auth.").into_response();
        }
    }
    ws.on_upgrade(move |socket| {
        if is_holder {
            Box::pin(handle_holder_ws(socket, state, session_id)) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        } else {
            Box::pin(handle_controller_ws(socket, state, session_id))
        }
    })
    .into_response()
}

async fn handle_holder_ws(mut socket: WebSocket, state: WebState, session_id: String) {
    if state.cords.is_tombstoned(&session_id) {
        let reap = WireFrame::CtrlTombstoneReap(1).encode();
        let _ = socket.send(Message::Binary(reap.into())).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let ctrl_tx = {
        let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get_mut(&session_id) else {
            return;
        };
        entry.holder_tx = Some(tx);
        entry.ctrl_tx.clone()
    };

    let (mut sink, mut stream) = socket.split();
    let mut reasm = WireReassembler::new();
    let mut rx_buf = Vec::<u8>::new();
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(bytes) => {
                    if sink.send(Message::Binary(bytes.into())).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Binary(bin))) => {
                    rx_buf.extend_from_slice(&bin);
                    loop {
                        let decoded = match reasm.decode_next(&mut rx_buf) {
                            Ok(Some(f)) => f,
                            Ok(None) => break,
                            Err(_) => {
                                reasm.reset();
                                rx_buf.clear();
                                break;
                            }
                        };
                        match &decoded {
                            WireFrame::Welcome(_) | WireFrame::Dict(_) | WireFrame::Frame(_) => {
                                let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                if let Some(entry) = map.get_mut(&session_id) {
                                    let pkts = decoded.encode_packets(&mut entry.boot_frag_id);
                                    match decoded {
                                        WireFrame::Welcome(_) => {
                                            entry.boot_welcome = pkts;
                                            entry.boot_dict.clear();
                                            entry.boot_frame.clear();
                                        }
                                        WireFrame::Dict(_) => entry.boot_dict = pkts,
                                        WireFrame::Frame(_) => entry.boot_frame = pkts,
                                        _ => {}
                                    }
                                }
                            }
                            WireFrame::SpoolChunk { offset, kind, data } => {
                                let sid = session_id.clone();
                                let cords = Arc::clone(&state.cords);
                                let (off, k, d) = (*offset, *kind, data.clone());
                                let ack = tokio::task::spawn_blocking(move || cords.record_spool_chunk(&sid, off, k, &d))
                                    .await
                                    .ok()
                                    .flatten();
                                if let Some(confirmed) = ack {
                                    if sink.send(Message::Binary(WireFrame::CtrlSpoolAck(confirmed).encode().into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    let _ = ctrl_tx.send(bin.to_vec());
                }
                Some(Ok(Message::Close(_))) | None => break,
                _ => {}
            }
        }
    }

    {
        let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entry) = map.get_mut(&session_id) {
            entry.holder_tx = None;
        }
    }
}

async fn handle_controller_ws(mut socket: WebSocket, state: WebState, session_id: String) {
    let (mut ctrl_rx, bootstrap) = {
        let map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get(&session_id) else {
            return;
        };
        let mut boot = Vec::with_capacity(
            entry.boot_welcome.len() + entry.boot_dict.len() + entry.boot_frame.len(),
        );
        boot.extend(entry.boot_welcome.iter().cloned());
        boot.extend(entry.boot_dict.iter().cloned());
        boot.extend(entry.boot_frame.iter().cloned());
        (entry.ctrl_tx.subscribe(), boot)
    };
    for b in bootstrap {
        if socket.send(Message::Binary(b.into())).await.is_err() {
            return;
        }
    }
    loop {
        tokio::select! {
            ev = ctrl_rx.recv() => match ev {
                Ok(bin) => {
                    if socket.send(Message::Binary(bin.into())).await.is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Binary(bin))) => {
                    let tx = {
                        let map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                        map.get(&session_id).and_then(|e| e.holder_tx.clone())
                    };
                    if let Some(htx) = tx {
                        let _ = htx.send(bin.to_vec());
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    if socket.send(Message::Pong(p)).await.is_err() {
                        break;
                    }
                }
                Some(Ok(Message::Close(_))) | None => break,
                _ => {}
            }
        }
    }
}

#[derive(Deserialize)]
pub struct RegisterCordReq {
    pub session_id: String,
    #[serde(default)]
    pub token: Option<String>,
}

pub async fn register_cord_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<RegisterCordReq>,
) -> Response {
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Operator role required."}))).into_response();
    }
    match state.cords.register(&req.session_id, req.token.as_deref()) {
        Ok((token, _)) => (
            StatusCode::OK,
            Json(json!({
                "session_id": req.session_id,
                "token": token,
                "ws_path": format!("/ws/cord/{}", req.session_id),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

pub async fn tombstone_cord_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Operator role required."}))).into_response();
    }
    match state.cords.tombstone(&session_id) {
        Ok(was_connected) => (
            StatusCode::OK,
            Json(json!({
                "session_id": session_id,
                "tombstoned": true,
                "delivered": was_connected,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))).into_response(),
    }
}

pub async fn list_cords_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Operator role required."}))).into_response();
    }
    let cords = tokio::task::spawn_blocking(move || state.cords.list())
        .await
        .unwrap_or_default();
    (StatusCode::OK, Json(json!({ "cords": cords }))).into_response()
}

pub(crate) fn try_export_cord_html(store: &FsPath, target: &str, run: u64) -> Option<Result<String, String>> {
    let cord_dir = store.join("cords").join(target);
    if !cord_dir.is_dir() {
        return None;
    }
    Some((|| {
        let sp = SpoolDir::open_or_create(&cord_dir, 24, 80, Codec::Zstd)
            .map_err(|e| format!("Failed to open cord spool: {e}"))?;
        let arch = sp
            .assemble_archive()
            .map_err(|e| format!("Failed to assemble Pinot archive: {e:?}"))?;
        let title = format!("{target} · run {run}");
        th::pinot::export::export_html(&arch, &title)
            .map_err(|e| format!("Failed to export Pinot player HTML: {e:?}"))
    })())
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    let d = h.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&d);
    out
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}
