//! Hub-side Bomgar WebSocket cord relay (`/ws/cord/{session_id}`) with:
//!   - Constant-time SHA-256 bearer-token authentication (`403` before upgrade)
//!   - Per-viewer `Role::Operator` vs `Role::Viewer` RBAC (never dropped on attach)
//!   - Browser spool-tag rejection (`0x06`, `0x47`, `0x48`)
//!   - Durable controller-side `SpoolDir` persistence + monotonic `CTRL_SPOOL_ACK`
//!   - Anti-orphan `tombstoned` enforcement (`CTRL_TOMBSTONE_REAP` on reconnect)
//!   - Isolated per-client `CTRL_SEEK`/`CTRL_LIVE` (`detached` flag + `DN_TIMED_FRAME`)
//!   - Bounded per-client queues & single active operator resize owner
use super::api::WebState;
use super::auth::{check_same_origin, Role};
use super::cord_history::materialized_logical;
use super::cord_registry::CordClientSlot;
pub use super::cord_registry::CordRegistry;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use th::pinot::archive::PinotArchive;
use th::pinot::holder::HolderCore;
use th::pinot::player::PinotPlayer;
use th::pinot::wire::{DnEvent, TimedFrameKind, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use th::pinot::Tick;
use tokio::sync::mpsc;

const CLIENT_QUEUE_CAP: usize = 256;

#[derive(Deserialize)]
pub struct CordWsQuery {
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub catchup: Option<u8>,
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

pub(crate) fn is_spool_frame(frame: &WireFrame) -> bool {
    matches!(
        frame,
        WireFrame::SpoolChunk { .. } | WireFrame::CtrlSpoolAck(_) | WireFrame::CtrlTombstoneReap(_)
    )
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
    let token_ok = extract_cord_token(&headers, &q).is_some_and(|t| state.cords.verify_token(&session_id, &t));
    if is_holder {
        if !token_ok {
            return (StatusCode::FORBIDDEN, "Invalid holder cord token.").into_response();
        }
        return ws.on_upgrade(move |s| handle_holder_ws(s, state, session_id)).into_response();
    }
    if !check_same_origin(&headers) || !state.is_allowed_listener_host(&headers) {
        return (StatusCode::FORBIDDEN, "Cross-origin WebSocket rejected.").into_response();
    }
    let role = state.auth.session_role(&headers);
    if !token_ok && role != Some(Role::Operator) {
        return (StatusCode::FORBIDDEN, "Invalid controller cord auth.").into_response();
    }
    let is_operator = token_ok || role == Some(Role::Operator);
    let want_catchup = q.catchup == Some(1);
    ws.on_upgrade(move |s| handle_controller_ws(s, state, session_id, is_operator, want_catchup, want_catchup)).into_response()
}

async fn handle_holder_ws(mut socket: WebSocket, state: WebState, session_id: String) {
    if state.cords.is_tombstoned(&session_id) {
        let _ = socket.send(Message::Binary(WireFrame::CtrlTombstoneReap(1).encode().into())).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    {
        let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
        let Some(entry) = map.get_mut(&session_id) else { return };
        entry.holder_tx = Some(tx);
    }
    let (mut sink, mut stream) = socket.split();
    let mut reasm = WireReassembler::new();
    let mut rx_buf = Vec::<u8>::new();
    let mut out_fid = 1u32;
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(bytes) => if sink.send(Message::Binary(bytes.into())).await.is_err() { break },
                None => break,
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Binary(bin))) => {
                    rx_buf.extend_from_slice(&bin);
                    loop {
                        let decoded = match reasm.decode_next(&mut rx_buf) {
                            Ok(Some(f)) => f,
                            Ok(None) => break,
                            Err(_) => { reasm.reset(); rx_buf.clear(); break; }
                        };
                        match &decoded {
                            WireFrame::Welcome(_)
                            | WireFrame::Dict(_)
                            | WireFrame::Frame(_)
                            | WireFrame::History(_)
                            | WireFrame::TimedFrame { .. }
                            | WireFrame::Event(_) => {
                                let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                if let Some(entry) = map.get_mut(&session_id) {
                                    entry.fanout_downstream(&decoded, &mut out_fid);
                                }
                            }
                            WireFrame::SpoolChunk { offset, kind, data } => {
                                let sid = session_id.clone();
                                let cords = Arc::clone(&state.cords);
                                let (off, k, d) = (*offset, *kind, data.clone());
                                let ack = tokio::task::spawn_blocking(move || cords.record_spool_chunk(&sid, off, k, &d))
                                    .await.ok().flatten();
                                if let Some(confirmed) = ack {
                                    {
                                        let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                        if let Some(entry) = map.get_mut(&session_id) {
                                            entry.fanout_spool(&decoded, &mut out_fid);
                                        }
                                    }
                                    if sink.send(Message::Binary(WireFrame::CtrlSpoolAck(confirmed).encode().into())).await.is_err() {
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Some(Ok(Message::Close(_))) | None => break,
                _ => {}
            }
        }
    }
    let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) = map.get_mut(&session_id) {
        entry.holder_tx = None;
    }
}

pub(super) async fn handle_controller_ws_with_role(
    socket: WebSocket,
    state: WebState,
    session_id: String,
    is_operator: bool,
    want_timed: bool,
    want_catchup: bool,
) {
    handle_controller_ws(socket, state, session_id, is_operator, want_timed, want_catchup).await;
}

async fn handle_controller_ws(
    mut socket: WebSocket,
    state: WebState,
    session_id: String,
    is_operator: bool,
    want_timed: bool,
    want_catchup: bool,
) {
    let catchup_boot = if want_timed && want_catchup {
        let cords = Arc::clone(&state.cords);
        let sid = session_id.clone();
        tokio::task::spawn_blocking(move || cords.catchup_packets(&sid)).await.ok().flatten()
    } else {
        None
    };
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(CLIENT_QUEUE_CAP);
    let init = {
        let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get_mut(&session_id).map(|entry| {
            let cid = entry.next_cid;
            entry.next_cid += 1;
            // Only the very first operator on an unclaimed cord claims initial Fit (§6.1).
            if is_operator && entry.resize_owner.is_none() && cid == 1 {
                entry.resize_owner = Some(cid);
            }
            let is_owner = entry.resize_owner == Some(cid);
            let mut boot = catchup_boot.unwrap_or_else(|| entry.bootstrap_packets(want_timed));
            boot.push(WireFrame::Event(DnEvent::ResizeOwner(is_owner)).encode());
            entry.clients.insert(
                cid,
                CordClientSlot { tx, needs_resync: false, detached: false, want_timed },
            );
            (cid, boot)
        })
    };
    let Some((cid, boot)) = init else {
        let _ = socket.close().await;
        return;
    };
    for b in boot {
        if socket.send(Message::Binary(b.into())).await.is_err() {
            remove_client(&state, &session_id, cid);
            return;
        }
    }
    let mut reasm = WireReassembler::new();
    let mut rx_buf = Vec::<u8>::new();
    let mut local_fid = 1u32;
    loop {
        let resync_boot = {
            let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
            map.get_mut(&session_id).and_then(|e| {
                if e.clients.get(&cid).is_some_and(|c| c.needs_resync) {
                    if let Some(c) = e.clients.get_mut(&cid) {
                        c.needs_resync = false;
                    }
                    Some(e.bootstrap_packets(want_timed))
                } else {
                    None
                }
            })
        };
        if let Some(packets) = resync_boot {
            for pkt in packets {
                if socket.send(Message::Binary(pkt.into())).await.is_err() {
                    remove_client(&state, &session_id, cid);
                    return;
                }
            }
        }
        tokio::select! {
            out = rx.recv() => match out {
                Some(bin) => if socket.send(Message::Binary(bin.into())).await.is_err() { break },
                None => break,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Binary(bin))) => {
                    rx_buf.extend_from_slice(&bin);
                    loop {
                        let frame = match reasm.decode_next(&mut rx_buf) {
                            Ok(Some(f)) => f,
                            Ok(None) => break,
                            Err(_) => {
                                rx_buf.clear();
                                reasm.reset();
                                break;
                            }
                        };
                        if is_spool_frame(&frame) {
                            continue;
                        }
                        if frame.requires_control() && !is_operator {
                            continue;
                        }
                        match frame {
                            WireFrame::CtrlSeek(tick) => {
                                let cords = Arc::clone(&state.cords);
                                let sid = session_id.clone();
                                let res = tokio::task::spawn_blocking(move || seek_cord(&cords, &sid, tick))
                                    .await.ok().flatten();
                                if let Some((dict_b, frame_b, snap_gen)) = res {
                                    {
                                        let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                        if let Some(slot) = map.get_mut(&session_id).and_then(|e| e.clients.get_mut(&cid)) {
                                            slot.detached = true;
                                        }
                                    }
                                    if want_timed {
                                        let tf = WireFrame::TimedFrame {
                                            kind: TimedFrameKind::SeekPreview,
                                            abs_tick: tick,
                                            snapshot_gen: snap_gen,
                                            dict_bytes: dict_b,
                                            frame_bytes: frame_b,
                                        };
                                        for pkt in tf.encode_packets(&mut local_fid) {
                                            if socket.send(Message::Binary(pkt.into())).await.is_err() { break; }
                                        }
                                    } else {
                                        for pkt in WireFrame::Dict(dict_b).encode_packets(&mut local_fid) {
                                            if socket.send(Message::Binary(pkt.into())).await.is_err() { break; }
                                        }
                                        for pkt in WireFrame::Frame(frame_b).encode_packets(&mut local_fid) {
                                            if socket.send(Message::Binary(pkt.into())).await.is_err() { break; }
                                        }
                                    }
                                }
                            }
                            WireFrame::CtrlLive => {
                                let boot = {
                                    let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                    map.get_mut(&session_id).map(|e| {
                                        if let Some(slot) = e.clients.get_mut(&cid) {
                                            slot.detached = false;
                                        }
                                        e.bootstrap_packets(want_timed)
                                    }).unwrap_or_default()
                                };
                                for pkt in boot {
                                    if socket.send(Message::Binary(pkt.into())).await.is_err() { break; }
                                }
                            }
                            WireFrame::CtrlHistory { thalt_slot, before_line, count } => {
                                let _ = thalt_slot;
                                let cords = Arc::clone(&state.cords);
                                let sid = session_id.clone();
                                let local = tokio::task::spawn_blocking(move || cords.history_slice(&sid, before_line, count))
                                    .await.ok().flatten();
                                let htx = {
                                    let map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                    map.get(&session_id).and_then(|e| e.holder_tx.clone())
                                };
                                match (local, htx) {
                                    (Some((true, hbytes)), _) | (Some((false, hbytes)), None) => {
                                        for pkt in WireFrame::History(hbytes).encode_packets(&mut local_fid) {
                                            if socket.send(Message::Binary(pkt.into())).await.is_err() { break; }
                                        }
                                    }
                                    (_, Some(tx)) => {
                                        for pkt in frame.encode_packets(&mut local_fid) {
                                            let _ = tx.send(pkt);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            WireFrame::CtrlResize { .. } => {
                                let htx = {
                                    let map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                    map.get(&session_id)
                                        .filter(|e| e.resize_owner == Some(cid))
                                        .and_then(|e| e.holder_tx.clone())
                                };
                                if let Some(tx) = htx {
                                    let _ = tx.send(frame.encode());
                                }
                            }
                            other => {
                                let htx = {
                                    let map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
                                    map.get(&session_id).and_then(|e| e.holder_tx.clone())
                                };
                                if let Some(tx) = htx {
                                    for pkt in other.encode_packets(&mut local_fid) {
                                        let _ = tx.send(pkt);
                                    }
                                }
                            }
                        }
                    }
                }
                Some(Ok(Message::Ping(p))) => if socket.send(Message::Pong(p)).await.is_err() { break },
                Some(Ok(Message::Close(_))) | None => break,
                _ => {}
            }
        }
    }
    remove_client(&state, &session_id, cid);
}

fn remove_client(state: &WebState, session_id: &str, cid: u64) {
    let mut map = state.cords.entries.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(e) = map.get_mut(session_id) {
        e.clients.remove(&cid);
        if e.resize_owner == Some(cid) {
            e.on_resize_owner_disconnect();
        }
    }
}

pub(crate) fn seek_cord(cords: &CordRegistry, session_id: &str, tick: u64) -> Option<(Vec<u8>, Vec<u8>, u64)> {
    let snap_gen = {
        let map = cords.entries.lock().unwrap_or_else(|p| p.into_inner());
        map.get(session_id)?.snapshot_gen()
    };
    let arch = cords.snapshot_archive(session_id)?;
    let (d, f) = seek_from_archive(arch, tick)?;
    Some((d, f, snap_gen))
}

fn seek_from_archive(arch: PinotArchive, tick: u64) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut player = PinotPlayer::from_archive(arch);
    player.step_to(Tick(tick)).ok()?;
    let mut dict = Vec::new();
    player.glyphs.snapshot().encode(&mut dict);
    let mut logical_arena = materialized_logical(&player).into_owned();
    let safe_head = player.logical_head.min(logical_arena.lines.len() as u64);
    if safe_head > 0 {
        let last = &mut logical_arena.lines[safe_head as usize - 1];
        let tb = player.logical_tail_bytes as usize;
        if tb < last.text.len() && last.text.is_char_boundary(tb) {
            last.text.truncate(tb);
            last.hard_newline = false;
        }
    }
    let frame = HolderCore::<()>::build_frame_keyframe_bytes(
        &player.spatial,
        &player.glyphs,
        &logical_arena,
        safe_head,
        player.logical_tail_bytes,
        player.mouse_mode,
    );
    Some((dict, frame))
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
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    match state.cords.register(&req.session_id, req.token.as_deref()) {
        Ok((token, _)) => (StatusCode::OK, Json(json!({
            "session_id": req.session_id,
            "token": token,
            "ws_path": format!("/ws/cord/{}", req.session_id),
        }))).into_response(),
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
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    match state.cords.tombstone(&session_id) {
        Ok(was_connected) => (StatusCode::OK, Json(json!({
            "session_id": session_id, "tombstoned": true, "delivered": was_connected,
        }))).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, Json(json!({"error": e}))).into_response(),
    }
}

pub async fn list_cords_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Operator role required."}))).into_response();
    }
    let cords = tokio::task::spawn_blocking(move || state.cords.list()).await.unwrap_or_default();
    (StatusCode::OK, Json(json!({ "cords": cords }))).into_response()
}

#[cfg(feature = "player")]
pub(crate) fn try_export_cord_html(store: &std::path::Path, target: &str, run: u64) -> Option<Result<String, String>> {
    use th::pinot::spool::SpoolDir;
    use th::pinot::Codec;
    let cord_dir = store.join("cords").join(target);
    if !cord_dir.is_dir() || !cord_dir.join("meta.bin").is_file() {
        return None;
    }
    Some((|| {
        let sp = SpoolDir::open_or_create(&cord_dir, 24, 80, Codec::Zstd)
            .map_err(|e| format!("Failed to open cord spool: {e}"))?;
        let arch = sp.assemble_archive().map_err(|e| format!("Failed to assemble Pinot archive: {e:?}"))?;
        th::pinot::export::export_html(&arch, &format!("{target} · run {run}"))
            .map_err(|e| format!("Failed to export Pinot player HTML: {e:?}"))
    })())
}
