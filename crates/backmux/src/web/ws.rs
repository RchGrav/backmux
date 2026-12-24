//! WebSocket endpoint (`/ws`) serving both TLS verification echo and live event push.
use super::api::WebState;
use super::auth::{check_same_origin, Role};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if !check_same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "Cross-origin WebSocket rejected.").into_response();
    }
    if !state.is_allowed_listener_host(&headers) {
        return (StatusCode::FORBIDDEN, "Invalid Host header on loopback WebSocket.").into_response();
    }
    let role = state.auth.session_role(&headers);
    ws.on_upgrade(move |socket| handle_socket(socket, state, role))
        .into_response()
}

async fn handle_socket(mut socket: WebSocket, state: WebState, role: Option<Role>) {
    let mut events_rx = state.events.subscribe();
    let hello = json!({
        "type": "hello",
        "authenticated": role.is_some(),
        "role": role.map(Role::as_str),
        "project": state.project_name,
        "integration_branch": state.integration_branch,
        "seq": state.events.current_seq(),
        "tls": state.tls_active,
    });
    if socket.send(Message::Text(hello.to_string().into())).await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            ev = events_rx.recv() => {
                if role.is_none() {
                    continue; // Unauthenticated sockets only get ping/pong diagnostics.
                }
                match ev {
                    Ok(change) => {
                        let msg = json!({
                            "type": "change",
                            "seq": change.seq,
                            "kind": change.kind,
                            "ts_ms": change.ts_ms,
                        });
                        if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let msg = json!({
                            "type": "resync",
                            "seq": state.events.current_seq(),
                        });
                        if socket.send(Message::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                let Some(Ok(msg)) = incoming else {
                    break;
                };
                match msg {
                    Message::Text(text) => {
                        let reply = match serde_json::from_str::<Value>(&text) {
                            Ok(val) if val["type"] == "ping" => json!({
                                "type": "pong",
                                "payload": val.get("payload").cloned().unwrap_or(Value::Null),
                                "authenticated": role.is_some(),
                                "role": role.map(Role::as_str),
                                "seq": state.events.current_seq(),
                            }),
                            Ok(val) if val["type"] == "action" => {
                                let Some(r) = role else {
                                    let _ = socket.send(Message::Text(
                                        json!({"type": "error", "error": "Sign in required."}).to_string().into()
                                    )).await;
                                    continue;
                                };
                                let id = val.get("id").cloned().unwrap_or(Value::Null);
                                let action = val["action"].as_str().unwrap_or_default().to_string();
                                let args = val.get("arguments").cloned().unwrap_or_else(|| json!({}));
                                let st = state.clone();
                                match tokio::task::spawn_blocking(move || st.call_action(r, &action, args, None)).await {
                                    Ok(Ok((body, _))) => json!({"type": "result", "id": id, "body": body, "seq": state.events.current_seq()}),
                                    Ok(Err((code, err))) => json!({"type": "error", "id": id, "status": code.as_u16(), "error": err}),
                                    Err(e) => json!({"type": "error", "id": id, "error": e.to_string()}),
                                }
                            }
                            _ => json!({"type": "echo", "text": text.as_str(), "seq": state.events.current_seq()}),
                        };
                        if socket.send(Message::Text(reply.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Message::Binary(bin) => {
                        if socket.send(Message::Binary(bin)).await.is_err() {
                            break;
                        }
                    }
                    Message::Ping(p) => {
                        if socket.send(Message::Pong(p)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Pong(_) => {}
                }
            }
        }
    }
}
