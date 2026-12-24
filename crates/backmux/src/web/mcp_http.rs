//! Streamable HTTP MCP endpoint (`/mcp`) and per-session key minting (`/api/mcp/key`).
//!
//! Authenticates via either the operator Bearer token/session cookie or a
//! scoped per-session Bearer key minted through `POST /api/mcp/key`. Reuses
//! `McpServer::handle_json_rpc_value` so HTTP and stdio expose the exact same
//! Backmux MCP tool catalog (`backmux_catalog`, `backmux_describe`,
//! `backmux_call`, `backmux_msg`, `backmux_delegate`, `screenshot`).
use super::api::WebState;
use super::auth::{check_same_origin, Role, SESSION_TTL};
use crate::api::CallerScope;
use crate::mcp::{registry::McpRegistry, McpServer, McpServerConfig};
use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rand::RngCore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const MCP_SESSION_HEADER: &str = "mcp-session-id";
const MAX_HTTP_MCP_SESSIONS: usize = 64;
const MAX_MCP_BODY_BYTES: usize = 1024 * 1024;

pub enum HubError {
    Forbidden,
    Internal(String),
}

struct HttpMcpSession {
    role: Role,
    last_used: Instant,
    server: Arc<Mutex<McpServer>>,
}

/// Live MCP sessions served over Streamable HTTP.
#[derive(Default)]
pub struct McpHttpHub {
    sessions: Mutex<HashMap<String, HttpMcpSession>>,
}

impl McpHttpHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn new_session_id() -> String {
        let mut bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn open_server(state: &WebState, role: Role, session_id: &str) -> Result<McpServer, String> {
        let backmux_bin = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "backmux".into());
        let (verbs, operator, local_account) = match role {
            Role::Operator => (
                vec![
                    "acp".into(),
                    "manager".into(),
                    "run".into(),
                    "stop".into(),
                    "send".into(),
                    "msg".into(),
                ],
                true,
                true,
            ),
            Role::Viewer => (vec!["manager".into()], false, false),
        };
        let cfg = McpServerConfig {
            session_id: session_id.to_string(),
            registry_path: McpRegistry::default_path(),
            vault_path: Some(state.store_dir.join("vault")),
            expose: Vec::new(),
            backmux_bin,
            verbs,
            control: role == Role::Operator,
            store_dir: state.store_dir.clone(),
            caller: CallerScope {
                operator,
                local_account,
                cwd: Some(state.project_root.clone()),
                ..Default::default()
            },
        };
        McpServer::open(cfg).map_err(|e| e.to_string())
    }

    pub fn get_or_create(
        &self,
        state: &WebState,
        role: Role,
        auth_session_id: &str,
        header_sid: Option<&str>,
    ) -> Result<(String, Arc<Mutex<McpServer>>), HubError> {
        let now = Instant::now();
        {
            let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            map.retain(|_, s| now.duration_since(s.last_used) < SESSION_TTL);
            if let Some(sid) = header_sid.filter(|s| !s.is_empty()) {
                if let Some(sess) = map.get_mut(sid) {
                    if sess.role != role {
                        return Err(HubError::Forbidden);
                    }
                    sess.last_used = now;
                    return Ok((sid.to_string(), Arc::clone(&sess.server)));
                }
            }
        }
        let sid = Self::new_session_id();
        let srv = Arc::new(Mutex::new(
            Self::open_server(state, role, auth_session_id).map_err(HubError::Internal)?,
        ));
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, s| now.duration_since(s.last_used) < SESSION_TTL);
        while map.len() >= MAX_HTTP_MCP_SESSIONS {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            } else {
                break;
            }
        }
        map.insert(
            sid.clone(),
            HttpMcpSession {
                role,
                last_used: now,
                server: Arc::clone(&srv),
            },
        );
        Ok((sid, srv))
    }

    pub fn remove(&self, sid: &str, role: Role) -> Result<bool, HubError> {
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(sess) = map.get(sid) {
            if sess.role != role {
                return Err(HubError::Forbidden);
            }
        }
        Ok(map.remove(sid).is_some())
    }
}

#[derive(Deserialize, Default)]
pub struct MintMcpKeyReq {
    #[serde(default)]
    session_id: Option<String>,
}

/// `POST /api/mcp/key` — mint a per-session Bearer key for remote/native HTTP MCP clients.
pub async fn mint_mcp_key_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: Option<Json<MintMcpKeyReq>>,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": "Cross-origin request rejected."})),
        )
            .into_response();
    }
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Operator authentication required."})),
        )
            .into_response();
    }
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": msg})),
        )
            .into_response();
    }
    let session_id = body
        .and_then(|b| b.session_id.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("mcp-{}", McpHttpHub::new_session_id()));
    let key = state.auth.mint_mcp_key(&session_id, Role::Operator);
    (
        StatusCode::OK,
        Json(json!({
            "ok": true,
            "key": key,
            "session_id": session_id,
            "endpoint": "/mcp",
        })),
    )
        .into_response()
}

/// `POST /mcp` — Streamable HTTP JSON-RPC 2.0 endpoint.
pub async fn mcp_post_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "Cross-origin MCP request rejected.").into_response();
    }
    let Some((role, auth_sid)) = state.auth.verify_mcp_auth(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32001, "message": "MCP authentication required."}})),
        )
            .into_response();
    };
    if body.len() > MAX_MCP_BODY_BYTES {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "MCP request exceeds 1 MiB limit."}})),
        )
            .into_response();
    }
    let val: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}})),
            )
                .into_response();
        }
    };
    let header_sid = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        let (sid, srv) = st
            .mcp_hub
            .get_or_create(&st, role, &auth_sid, header_sid.as_deref())?;
        let mut guard = srv.lock().unwrap_or_else(|p| p.into_inner());
        let reply = guard.handle_json_rpc_value(val);
        Ok::<(String, Option<Value>), HubError>((sid, reply))
    })
    .await;

    match res {
        Ok(Ok((sid, Some(reply)))) => {
            let mut resp = (StatusCode::OK, Json(reply)).into_response();
            if let Ok(hv) = HeaderValue::from_str(&sid) {
                resp.headers_mut().insert(MCP_SESSION_HEADER, hv);
            }
            resp
        }
        Ok(Ok((sid, None))) => {
            let mut resp = StatusCode::ACCEPTED.into_response();
            if let Ok(hv) = HeaderValue::from_str(&sid) {
                resp.headers_mut().insert(MCP_SESSION_HEADER, hv);
            }
            resp
        }
        Ok(Err(HubError::Forbidden)) => (
            StatusCode::FORBIDDEN,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32003, "message": "MCP session belongs to a different role."}})),
        )
            .into_response(),
        Ok(Err(HubError::Internal(e))) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": e}})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": e.to_string()}})),
        )
            .into_response(),
    }
}

/// `GET /mcp` — event-driven SSE stream pushing Backmux change notifications.
pub async fn mcp_get_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "Cross-origin MCP request rejected.").into_response();
    }
    if state.auth.verify_mcp_auth(&headers).is_none() {
        return (StatusCode::UNAUTHORIZED, "MCP authentication required.").into_response();
    }
    let mut rx = state.events.subscribe();
    let stream = async_stream::stream! {
        let ready = json!({"jsonrpc": "2.0", "method": "notifications/backmux/ready", "params": {"seq": state.events.current_seq()}});
        yield Ok::<_, Infallible>(axum::body::Bytes::from(format!("event: message\ndata: {ready}\n\n")));
        while let Ok(ev) = rx.recv().await {
            let msg = json!({"jsonrpc": "2.0", "method": "notifications/backmux/change", "params": ev});
            yield Ok::<_, Infallible>(axum::body::Bytes::from(format!("event: message\ndata: {msg}\n\n")));
        }
    };
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(stream),
    )
        .into_response()
}

/// `DELETE /mcp` — terminate a Streamable HTTP MCP session by `Mcp-Session-Id`.
pub async fn mcp_delete_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (StatusCode::FORBIDDEN, "Cross-origin MCP request rejected.").into_response();
    }
    let Some((role, _)) = state.auth.verify_mcp_auth(&headers) else {
        return (StatusCode::UNAUTHORIZED, "MCP authentication required.").into_response();
    };
    if let Some(sid) = headers.get(MCP_SESSION_HEADER).and_then(|v| v.to_str().ok()) {
        if let Err(HubError::Forbidden) = state.mcp_hub.remove(sid, role) {
            return (StatusCode::FORBIDDEN, "MCP session belongs to a different role.")
                .into_response();
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::auth::AuthStore;
    use crate::web::events::EventHub;
    use crate::web::state::{StatusTracker, WebStatusFile};
    use axum::routing::post;
    use axum::Router;

    fn test_state(dir: &std::path::Path) -> (WebState, String, String) {
        let store = dir.join("store");
        let proj = dir.join("proj");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::create_dir_all(&proj).unwrap();
        let (auth, op_tok, viewer_tok) = AuthStore::load_or_create(&store, None, None).unwrap();
        let events = EventHub::new();
        let status = StatusTracker::new(&store, WebStatusFile::default());
        let state = WebState::new(
            store,
            proj,
            auth,
            events,
            false,
            vec![],
            false,
            status,
            Arc::new(tokio::sync::Notify::new()),
        );
        (state, op_tok.unwrap(), viewer_tok.unwrap())
    }

    #[tokio::test]
    async fn streamable_http_mcp_lifecycle_and_auth() {
        let tmp = tempfile::tempdir().unwrap();
        let (state, op_tok, _) = test_state(tmp.path());
        let app = Router::new()
            .route("/api/mcp/key", post(mint_mcp_key_handler))
            .route(
                "/mcp",
                post(mcp_post_handler)
                    .get(mcp_get_handler)
                    .delete(mcp_delete_handler),
            )
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        // Unauthenticated POST /mcp returns 401.
        let unauth = client
            .post(format!("{base}/mcp"))
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Mint per-session MCP key with operator token.
        let key_resp = client
            .post(format!("{base}/api/mcp/key"))
            .bearer_auth(&op_tok)
            .json(&json!({"session_id": "agent-http-1"}))
            .send()
            .await
            .unwrap();
        assert_eq!(key_resp.status(), StatusCode::OK);
        let key_json: Value = key_resp.json().await.unwrap();
        let mcp_key = key_json["key"].as_str().unwrap().to_string();

        // initialize -> gets Mcp-Session-Id header.
        let init_resp = client
            .post(format!("{base}/mcp"))
            .bearer_auth(&mcp_key)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(init_resp.status(), StatusCode::OK);
        let sid = init_resp
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        // notifications/initialized -> 202 Accepted.
        let notif = client
            .post(format!("{base}/mcp"))
            .bearer_auth(&mcp_key)
            .header(MCP_SESSION_HEADER, &sid)
            .json(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .send()
            .await
            .unwrap();
        assert_eq!(notif.status(), StatusCode::ACCEPTED);

        // tools/list -> includes backmux_catalog, backmux_call, backmux_msg.
        let list_resp = client
            .post(format!("{base}/mcp"))
            .bearer_auth(&mcp_key)
            .header(MCP_SESSION_HEADER, &sid)
            .json(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_json: Value = list_resp.json().await.unwrap();
        let names: Vec<&str> = list_json["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names.contains(&"backmux_catalog"), "{names:?}");
        assert!(names.contains(&"backmux_call"), "{names:?}");
        assert!(names.contains(&"backmux_msg"), "{names:?}");

        // DELETE /mcp -> 204 No Content.
        let del_resp = client
            .delete(format!("{base}/mcp"))
            .bearer_auth(&mcp_key)
            .header(MCP_SESSION_HEADER, &sid)
            .send()
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
        srv.abort();
    }

    #[tokio::test]
    async fn viewer_cannot_hijack_operator_mcp_session_and_body_cap_enforced() {
        let tmp = tempfile::tempdir().unwrap();
        let (state, op_tok, viewer_tok) = test_state(tmp.path());
        let app = Router::new()
            .route(
                "/mcp",
                post(mcp_post_handler)
                    .get(mcp_get_handler)
                    .delete(mcp_delete_handler),
            )
            .with_state(state);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let base = format!("http://{addr}");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let init_resp = client
            .post(format!("{base}/mcp"))
            .bearer_auth(&op_tok)
            .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05"}}))
            .send()
            .await
            .unwrap();
        assert_eq!(init_resp.status(), StatusCode::OK);
        let sid = init_resp
            .headers()
            .get(MCP_SESSION_HEADER)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        let hijack_post = client
            .post(format!("{base}/mcp"))
            .bearer_auth(&viewer_tok)
            .header(MCP_SESSION_HEADER, &sid)
            .json(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
            .send()
            .await
            .unwrap();
        assert_eq!(hijack_post.status(), StatusCode::FORBIDDEN);

        let hijack_del = client
            .delete(format!("{base}/mcp"))
            .bearer_auth(&viewer_tok)
            .header(MCP_SESSION_HEADER, &sid)
            .send()
            .await
            .unwrap();
        assert_eq!(hijack_del.status(), StatusCode::FORBIDDEN);

        let big = vec![b' '; MAX_MCP_BODY_BYTES + 1];
        let big_resp = client
            .post(format!("{base}/mcp"))
            .bearer_auth(&op_tok)
            .header("content-type", "application/json")
            .body(big)
            .send()
            .await
            .unwrap();
        assert_eq!(big_resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        srv.abort();
    }
}
