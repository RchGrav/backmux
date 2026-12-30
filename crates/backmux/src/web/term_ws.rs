//! Unified browser terminal endpoints:
//!   - `GET /api/terminals` (local Pinot sessions + legacy brokers + remote cords)
//!   - `POST /api/terminals` (spawns a real managed `backmux detach` PTY)
//!   - `GET /ws/terminal/{target}` (per-viewer RBAC proxy onto `<id>.pinot.sock` or `CordRegistry`,
//!     relaying unified broker `SizeState` / `SetResolution` / `ProposeSize` / `SizeResult` / `SizeCommitted`)
//!
//! Search and export handlers live in `term_export` and are re-exported here.
use super::api::WebState;
use super::auth::{check_same_origin, Role};
use super::cord_ws::{handle_controller_ws_with_role, is_spool_frame};
use super::sessions::{find_local_session, list_session_json, spawn_managed_shell};
pub use super::term_export::{export_terminal_handler, search_terminal_handler};
use crate::holder::size_authority::{
    SizeControlCmd, SizePolicy, SizeStreamMsg, CAPS_WANT_SIZE_MSG, TAG_DN_SIZE_MSG,
};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use th::pinot::wire::{caps, encode_handshake, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

pub struct TermHub {
    store_dir: PathBuf,
    // Observed active controller state per local session (authority lives in BrokerTap).
    controlled: Mutex<HashMap<String, bool>>,
}

impl TermHub {
    pub fn new(store_dir: &std::path::Path) -> Arc<Self> {
        Arc::new(Self {
            store_dir: store_dir.to_path_buf(),
            controlled: Mutex::new(HashMap::new()),
        })
    }

    pub fn store_dir(&self) -> &std::path::Path {
        &self.store_dir
    }

    pub fn has_resize_owner(&self, target: &str) -> bool {
        let map = self.controlled.lock().unwrap_or_else(|p| p.into_inner());
        map.get(target).copied().unwrap_or(false)
    }

    fn note_size_json(&self, target: &str, json_text: &str) {
        if let Ok(SizeStreamMsg::SizeState(st)) = serde_json::from_str::<SizeStreamMsg>(json_text) {
            let owned = match st.policy {
                SizePolicy::Fixed { .. } => true,
                SizePolicy::Fit { controller } => controller.is_some(),
            };
            let mut map = self.controlled.lock().unwrap_or_else(|p| p.into_inner());
            map.insert(target.to_owned(), owned);
        }
    }
}

fn extract_varint_payload(pkt: &[u8]) -> Option<&[u8]> {
    if pkt.len() < 2 {
        return None;
    }
    for (i, &b) in pkt[1..].iter().enumerate() {
        if i >= 10 {
            return None;
        }
        if (b & 0x80) == 0 {
            let hdr = 2 + i;
            return (hdr <= pkt.len()).then_some(&pkt[hdr..]);
        }
    }
    None
}

pub async fn list_terminals_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let Some(role) = state.auth.session_role(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Sign in required."})),
        )
            .into_response();
    };
    let store = state.store_dir.clone();
    let cords = Arc::clone(&state.cords);
    let terminals = tokio::task::spawn_blocking(move || {
        let mut rows = list_session_json(&store, &cords.list());
        for row in &mut rows {
            let id = row["id"].as_str().unwrap_or_default();
            let free = !state.terms.has_resize_owner(id) && !cords.has_resize_owner(id);
            row["resize_available"] = json!(role == Role::Operator && free);
        }
        rows
    })
    .await
    .unwrap_or_default();
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "role": role.as_str(),
            "features": {
                "ai": cfg!(feature = "ai"),
                "web": true,
                "monty": cfg!(feature = "monty"),
                "fx": false,
                "player": cfg!(feature = "player"),
            },
            "terminals": terminals,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct CreateTermReq {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    command: Option<Vec<String>>,
    #[serde(default)]
    console: bool,
}

pub async fn create_terminal_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<CreateTermReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Operator role required."})),
        )
            .into_response();
    }
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    let store = state.store_dir.clone();
    let cwd = req
        .cwd
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| state.project_root.clone());
    let res = tokio::task::spawn_blocking(move || {
        spawn_managed_shell(
            &store,
            req.name,
            req.rows.unwrap_or(30),
            req.cols.unwrap_or(120),
            &cwd,
            req.command,
            req.console,
        )
    })
    .await;
    match res {
        Ok(Ok((id, name))) => (
            StatusCode::OK,
            Json(json!({ "ok": true, "session_id": id, "name": name })),
        )
            .into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize, Default)]
pub struct TermWsQuery {
    #[serde(default)]
    catchup: Option<u8>,
    #[serde(default)]
    view: Option<String>,
    #[serde(default)]
    claim_fit: Option<u8>,
}

pub(super) async fn lookup_local_session(
    store: PathBuf,
    target: String,
) -> Option<super::sessions::LocalSessionInfo> {
    tokio::task::spawn_blocking(move || find_local_session(&store, &target))
        .await
        .ok()
        .flatten()
}

pub async fn terminal_ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<WebState>,
    Path(target): Path<String>,
    Query(q): Query<TermWsQuery>,
    headers: HeaderMap,
) -> Response {
    if !check_same_origin(&headers) || !state.is_allowed_listener_host(&headers) {
        return (StatusCode::FORBIDDEN, "Cross-origin WebSocket rejected.").into_response();
    }
    let Some(role) = state.auth.session_role(&headers) else {
        return (StatusCode::UNAUTHORIZED, "Sign in required.").into_response();
    };
    let is_operator = role == Role::Operator;
    let want_catchup = q.catchup == Some(1);
    if let Some(sess) = lookup_local_session(state.store_dir.clone(), target.clone()).await {
        if sess.has_pinot_sock {
            return ws
                .on_upgrade(move |socket| async move {
                    let auth = Arc::clone(&state.auth);
                    let store = state.store_dir.clone();
                    let stream = proxy_unix_pinot(
                        socket,
                        state,
                        sess.id,
                        sess.pinot_sock,
                        is_operator,
                        want_catchup,
                        q.view,
                        q.claim_fit,
                    );
                    super::paired_ws::while_authorized(auth, &store, headers, stream).await;
                })
                .into_response();
        }
        return (
            StatusCode::CONFLICT,
            "This session uses a pre-upgrade broker without a live Pinot observer socket (rewind unavailable).",
        )
            .into_response();
    }
    ws.on_upgrade(move |socket| async move {
        let auth = Arc::clone(&state.auth);
        let store = state.store_dir.clone();
        let stream =
            handle_controller_ws_with_role(socket, state, target, is_operator, true, want_catchup);
        super::paired_ws::while_authorized(auth, &store, headers, stream).await;
    })
    .into_response()
}

/// Transparent per-viewer proxy to a broker's `<console_dir>/<id>.pinot.sock`.
/// Enforces RBAC before forwarding, rejects browser-originated spool tags, and
/// relays broker-serialized `SizeState`/`SizeResult`/`SizeCommitted` messages.
#[allow(clippy::too_many_arguments)]
async fn proxy_unix_pinot(
    mut socket: WebSocket,
    state: WebState,
    target_key: String,
    sock_path: PathBuf,
    is_operator: bool,
    want_catchup: bool,
    view_id: Option<String>,
    claim_fit: Option<u8>,
) {
    let std_sock = match crate::util::sys::connect_unix_socket_io(&sock_path) {
        Ok(s) if s.set_nonblocking(true).is_ok() => s,
        _ => {
            let _ = socket.close().await;
            return;
        }
    };
    let Ok(mut unix) = UnixStream::from_std(std_sock) else {
        let _ = socket.close().await;
        return;
    };
    let extra = if want_catchup { caps::WANT_CATCHUP } else { 0 };
    let c_caps = CAPS_WANT_SIZE_MSG
        | extra
        | if is_operator {
            caps::ROLE_CONTROL
                | caps::WANT_SUBBEAT
                | caps::WANT_MOUSE_OVERLAY
                | caps::WANT_TIMED_FRAMES
        } else {
            caps::WANT_SUBBEAT | caps::WANT_TIMED_FRAMES
        };
    if unix.write_all(&encode_handshake(c_caps)).await.is_err() {
        let _ = socket.close().await;
        return;
    }
    if view_id.is_some() || claim_fit.is_some() {
        let bind = SizeControlCmd::BindView {
            view_id: view_id.unwrap_or_default(),
            claim_fit: claim_fit == Some(1),
        }
        .encode_wire_packet();
        if unix.write_all(&bind).await.is_err() {
            let _ = socket.close().await;
            return;
        }
    }

    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut u_rx = Vec::<u8>::new();
    let mut u_frag_id = 1u32;
    let (mut u_rd, mut u_wr) = unix.split();
    let mut u_buf = vec![0u8; 64 * 1024];
    let mut c_rx = Vec::<u8>::new();
    let mut reasm = WireReassembler::new();
    loop {
        tokio::select! {
            got = u_rd.read(&mut u_buf) => match got {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    u_rx.extend_from_slice(&u_buf[..n]);
                    let mut consumed = 0usize;
                    let mut send_err = false;
                    let mut decode_err = false;
                    while let Ok(opt) = WireFrame::peek_packet_header(&u_rx[consumed..]) {
                        let Some((pkt_tag, total)) = opt else { break };
                        let pkt = u_rx[consumed..consumed + total].to_vec();
                        consumed += total;
                        if pkt_tag == TAG_DN_SIZE_MSG {
                            if let Some(payload) = extract_varint_payload(&pkt) {
                                if let Ok(txt) = std::str::from_utf8(payload) {
                                    state.terms.note_size_json(&target_key, txt);
                                    if ws_tx.send(Message::Text(txt.to_owned().into())).await.is_err() {
                                        send_err = true;
                                        break;
                                    }
                                }
                            }
                            continue;
                        }
                        if ws_tx.send(Message::Binary(pkt.into())).await.is_err() {
                            send_err = true;
                            break;
                        }
                    }
                    if consumed > 0 {
                        u_rx.drain(..consumed);
                    } else if WireFrame::peek_packet_header(&u_rx).is_err() {
                        decode_err = true;
                    }
                    if send_err || decode_err {
                        break;
                    }
                }
            },
            incoming = ws_rx.next() => match incoming {
                Some(Ok(Message::Text(txt))) => {
                    if txt.len() > 8192 {
                        continue;
                    }
                    if let Ok(cmd) = serde_json::from_str::<SizeControlCmd>(&txt) {
                        let pkt = cmd.encode_wire_packet();
                        if u_wr.write_all(&pkt).await.is_err() {
                            return;
                        }
                    }
                }
                Some(Ok(Message::Binary(bin))) => {
                    c_rx.extend_from_slice(&bin);
                    loop {
                        match reasm.decode_next(&mut c_rx) {
                            Ok(Some(frame)) => {
                                if is_spool_frame(&frame) { continue; }
                                if frame.requires_control() && !is_operator { continue; }
                                for pkt in frame.encode_packets(&mut u_frag_id) {
                                    if u_wr.write_all(&pkt).await.is_err() {
                                        return;
                                    }
                                }
                            }
                            Ok(None) => break,
                            Err(_) => {
                                c_rx.clear();
                                reasm.reset();
                                break;
                            }
                        }
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    if ws_tx.send(Message::Pong(p)).await.is_err() { break; }
                }
                Some(Ok(Message::Close(_))) | None => break,
                _ => {}
            }
        }
    }
}
