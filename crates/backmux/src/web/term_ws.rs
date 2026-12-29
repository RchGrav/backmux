//! Unified browser terminal endpoints:
//!   - `GET /api/terminals` (local Pinot sessions + legacy brokers + remote cords)
//!   - `POST /api/terminals` (spawns a real managed `backmux detach` PTY)
//!   - `GET /ws/terminal/{target}` (per-viewer RBAC proxy onto `<id>.pinot.sock` or `CordRegistry`)
//!
//! Search and export handlers live in `term_export` and are re-exported here.
use super::api::WebState;
use super::auth::{check_same_origin, Role};
use super::cord_ws::{handle_controller_ws_with_role, is_spool_frame};
use super::sessions::{find_local_session, list_session_json, spawn_managed_shell};
pub use super::term_export::{export_terminal_handler, search_terminal_handler};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use th::pinot::wire::{caps, encode_handshake, DnEvent, WireFrame};
use th::pinot::wire_frag::WireReassembler;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

type OperatorList = Vec<(u64, tokio::sync::mpsc::UnboundedSender<Vec<u8>>)>;

pub struct TermHub {
    store_dir: PathBuf,
    // Ordered list of operator viewers per local broker tap; index 0 is active resize owner.
    operators: Mutex<std::collections::HashMap<String, OperatorList>>,
    next_cid: crate::AtomicU64,
}

impl TermHub {
    pub fn new(store_dir: &std::path::Path) -> Arc<Self> {
        Arc::new(Self {
            store_dir: store_dir.to_path_buf(),
            operators: Mutex::new(std::collections::HashMap::new()),
            next_cid: crate::AtomicU64::new(1),
        })
    }

    pub fn store_dir(&self) -> &std::path::Path {
        &self.store_dir
    }

    fn register_viewer(
        &self,
        target: &str,
        is_operator: bool,
        evt_tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    ) -> (u64, bool) {
        let cid = self.next_cid.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if !is_operator {
            return (cid, false);
        }
        let mut map = self.operators.lock().unwrap_or_else(|p| p.into_inner());
        let list = map.entry(target.to_owned()).or_default();
        list.push((cid, evt_tx));
        (cid, list.len() == 1)
    }

    fn is_resize_owner(&self, target: &str, cid: u64) -> bool {
        let map = self.operators.lock().unwrap_or_else(|p| p.into_inner());
        map.get(target).and_then(|v| v.first()).is_some_and(|(id, _)| *id == cid)
    }

    fn unregister_viewer(&self, target: &str, cid: u64) {
        let mut map = self.operators.lock().unwrap_or_else(|p| p.into_inner());
        let Some(list) = map.get_mut(target) else { return };
        let was_owner = list.first().is_some_and(|(id, _)| *id == cid);
        list.retain(|(id, _)| *id != cid);
        if list.is_empty() {
            map.remove(target);
        } else if was_owner {
            let _ = list[0].1.send(WireFrame::Event(DnEvent::ResizeOwner(true)).encode());
        }
    }

    pub fn has_resize_owner(&self, target: &str) -> bool {
        let map = self.operators.lock().unwrap_or_else(|p| p.into_inner());
        map.get(target).is_some_and(|v| !v.is_empty())
    }
}

pub async fn list_terminals_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let Some(role) = state.auth.session_role(&headers) else {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "Sign in required."}))).into_response();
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
    }).await.unwrap_or_default();
    (StatusCode::OK, Json(json!({
        "ok": true,
        "role": role.as_str(),
        "features": {
            "ai": cfg!(feature = "ai"),
            "web": true,
            "monty": cfg!(feature = "monty"),
            "fx": cfg!(feature = "fx"),
            "player": cfg!(feature = "player"),
        },
        "terminals": terminals,
    }))).into_response()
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
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Cross-origin rejected."}))).into_response();
    }
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Operator role required."}))).into_response();
    }
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    let store = state.store_dir.clone();
    let cwd = req.cwd.map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| state.project_root.clone());
    let res = tokio::task::spawn_blocking(move || {
        spawn_managed_shell(&store, req.name, req.rows.unwrap_or(30), req.cols.unwrap_or(120),
                            &cwd, req.command, req.console)
    })
    .await;
    match res {
        Ok(Ok((id, name))) => (StatusCode::OK, Json(json!({ "ok": true, "session_id": id, "name": name }))).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e.to_string() }))).into_response(),
    }
}

#[derive(Deserialize, Default)]
pub struct TermWsQuery {
    #[serde(default)]
    catchup: Option<u8>,
}

pub(super) async fn lookup_local_session(store: PathBuf, target: String) -> Option<super::sessions::LocalSessionInfo> {
    tokio::task::spawn_blocking(move || find_local_session(&store, &target)).await.ok().flatten()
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
            return ws.on_upgrade(move |socket| proxy_unix_pinot(socket, state, sess.id, sess.pinot_sock, is_operator, want_catchup)).into_response();
        }
        return (
            StatusCode::CONFLICT,
            "This session uses a pre-upgrade broker without a live Pinot observer socket (rewind unavailable).",
        ).into_response();
    }
    ws.on_upgrade(move |socket| handle_controller_ws_with_role(socket, state, target, is_operator, true, want_catchup)).into_response()
}

/// Transparent per-viewer proxy to a broker's `<console_dir>/<id>.pinot.sock`.
/// Enforces RBAC before forwarding and rejects browser-originated spool tags.
async fn proxy_unix_pinot(
    mut socket: WebSocket,
    state: WebState,
    target_key: String,
    sock_path: PathBuf,
    is_operator: bool,
    want_catchup: bool,
) {
    let Ok(mut unix) = UnixStream::connect(&sock_path).await else {
        let _ = socket.close().await;
        return;
    };
    let extra = if want_catchup { caps::WANT_CATCHUP } else { 0 };
    let c_caps = extra | if is_operator {
        caps::ROLE_CONTROL | caps::WANT_SUBBEAT | caps::WANT_MOUSE_OVERLAY | caps::WANT_TIMED_FRAMES
    } else {
        caps::WANT_SUBBEAT | caps::WANT_TIMED_FRAMES
    };
    if unix.write_all(&encode_handshake(c_caps)).await.is_err() {
        let _ = socket.close().await;
        return;
    }
    let (evt_tx, mut evt_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let (cid, _is_initial_owner) = state.terms.register_viewer(&target_key, is_operator, evt_tx);
    let (mut ws_tx, mut ws_rx) = socket.split();
    let mut seen_welcome = false;
    let mut u_rx = Vec::<u8>::new();
    let mut u_frag_id = 1u32;
    let (mut u_rd, mut u_wr) = unix.split();
    let mut u_buf = vec![0u8; 64 * 1024];
    let mut c_rx = Vec::<u8>::new();
    let mut reasm = WireReassembler::new();
    loop {
        tokio::select! {
            Some(ev_bytes) = evt_rx.recv(), if seen_welcome => {
                if ws_tx.send(Message::Binary(ev_bytes.into())).await.is_err() {
                    break;
                }
            }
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
                        if ws_tx.send(Message::Binary(pkt.into())).await.is_err() {
                            send_err = true;
                            break;
                        }
                        if !seen_welcome && pkt_tag == th::pinot::wire::tag::DN_WELCOME {
                            seen_welcome = true;
                            while evt_rx.try_recv().is_ok() {}
                            let cur_owner = state.terms.is_resize_owner(&target_key, cid);
                            let ev = WireFrame::Event(DnEvent::ResizeOwner(cur_owner)).encode();
                            if ws_tx.send(Message::Binary(ev.into())).await.is_err() {
                                send_err = true;
                                break;
                            }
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
                Some(Ok(Message::Binary(bin))) => {
                    c_rx.extend_from_slice(&bin);
                    loop {
                        match reasm.decode_next(&mut c_rx) {
                            Ok(Some(frame)) => {
                                if is_spool_frame(&frame) { continue; }
                                if frame.requires_control() && !is_operator { continue; }
                                if matches!(frame, WireFrame::CtrlResize { .. })
                                    && !state.terms.is_resize_owner(&target_key, cid)
                                {
                                    continue;
                                }
                                for pkt in frame.encode_packets(&mut u_frag_id) {
                                    if u_wr.write_all(&pkt).await.is_err() {
                                        state.terms.unregister_viewer(&target_key, cid);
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
    state.terms.unregister_viewer(&target_key, cid);
}
