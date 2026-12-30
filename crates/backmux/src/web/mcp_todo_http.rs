//! Exposed Streamable HTTP Todo MCP endpoint (`/mcp/todo`) and tunnel/MCP management routes (#201, #202).
//!
//! Keeps `/mcp/todo` strictly isolated from the full `/mcp` terminal/process broker:
//! - Authenticates ONLY via `Authorization: Bearer` (OAuth 2.1 tokens audience-bound
//!   to `/mcp/todo` or explicit local operator/viewer Bearer tokens — NEVER browser
//!   OIDC / session cookies).
//! - Advertises RFC 9728 `WWW-Authenticate: Bearer resource_metadata="..."` on `401`.
//! - Immediately evicts live `Mcp-Session-Id` state when an OAuth grant is revoked.
use super::api::WebState;
use super::auth::{check_same_origin, extract_bearer, Role, SESSION_TTL};
use super::mcp_http::MCP_SESSION_HEADER;
use super::mcp_oauth::{
    authorization_server_metadata, authorize_get_handler, authorize_post_handler,
    protected_resource_metadata, register_client_handler, request_origin, revoke_handler,
    token_handler, McpOAuthStore, SUPPORTED_SCOPES,
};
use super::state::WebConfigFile;
use crate::mcp::todo_server::{TodoMcpConfig, TodoMcpRole, TodoMcpServer};
use crate::mcp::tunnel::{
    apply_tunnel_config_patch, read_live_tunnel_status, restart_tunnel_service,
    start_tunnel_service, stop_tunnel_service, TunnelConfigFile,
};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::RngCore;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const MAX_TODO_HTTP_SESSIONS: usize = 64;
const MAX_TODO_MCP_BODY_BYTES: usize = 1024 * 1024;

struct TodoHttpSession {
    grant_id: String,
    role: TodoMcpRole,
    last_used: Instant,
    server: Arc<Mutex<TodoMcpServer>>,
    stream_active: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Clone, Debug)]
struct TodoBearerIdentity {
    grant_id: String,
    role: TodoMcpRole,
    client_name: String,
    lock_client_name: bool,
    expires_unix: Option<u64>,
}

enum TodoHubError {
    NotFound,
    Forbidden,
    Internal(String),
}

/// Shared state for `/mcp/todo` Streamable HTTP sessions and MCP OAuth 2.1 grants.
pub struct TodoMcpHttpState {
    pub oauth: McpOAuthStore,
    sessions: Mutex<HashMap<String, TodoHttpSession>>,
    changes: tokio::sync::watch::Sender<()>,
}

impl TodoMcpHttpState {
    pub fn new(store_dir: &Path) -> Arc<Self> {
        Arc::new(Self {
            oauth: McpOAuthStore::load(store_dir),
            sessions: Mutex::new(HashMap::new()),
            changes: tokio::sync::watch::channel(()).0,
        })
    }

    fn new_session_id() -> String {
        let mut bytes = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn evict_grant_sessions(&self, grant_id: &str) {
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        map.retain(|_, s| s.grant_id != grant_id);
        self.changes.send_replace(());
    }

    fn resolve_default_project(state: &WebState, cfg: &WebConfigFile) -> Result<PathBuf, String> {
        if let Some(sel) = cfg
            .todo_mcp_project
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            return crate::api::projects::resolve_registered_project_strict(
                &state.store_dir,
                Some(&state.project_root),
                sel,
            )
            .map(|entry| entry.root);
        }
        Ok(state.project_root.clone())
    }

    fn open_server(
        state: &WebState,
        cfg: &WebConfigFile,
        ident: &TodoBearerIdentity,
        sid: &str,
    ) -> Result<TodoMcpServer, String> {
        let proj_root = Self::resolve_default_project(state, cfg)?;
        let mut tcfg = TodoMcpConfig::new(state.store_dir.clone(), proj_root, ident.role);
        tcfg.session_id = sid.to_string();
        tcfg.client_name = ident.client_name.clone();
        tcfg.lock_client_name = ident.lock_client_name;
        TodoMcpServer::open(tcfg).map_err(|e| e.to_string())
    }

    fn get_or_create(
        &self,
        state: &WebState,
        cfg: &WebConfigFile,
        ident: &TodoBearerIdentity,
        header_sid: Option<&str>,
    ) -> Result<(String, Arc<Mutex<TodoMcpServer>>), TodoHubError> {
        let now = Instant::now();
        {
            let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
            map.retain(|_, s| now.duration_since(s.last_used) < SESSION_TTL);
            if let Some(sid) = header_sid.filter(|s| !s.is_empty()) {
                if let Some(sess) = map.get_mut(sid) {
                    if sess.grant_id != ident.grant_id || sess.role != ident.role {
                        return Err(TodoHubError::Forbidden);
                    }
                    sess.last_used = now;
                    return Ok((sid.to_string(), Arc::clone(&sess.server)));
                }
                return Err(TodoHubError::NotFound);
            }
        }
        let sid = Self::new_session_id();
        let srv = Arc::new(Mutex::new(
            Self::open_server(state, cfg, ident, &sid).map_err(TodoHubError::Internal)?,
        ));
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, s| now.duration_since(s.last_used) < SESSION_TTL);
        while map.len() >= MAX_TODO_HTTP_SESSIONS {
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
            TodoHttpSession {
                grant_id: ident.grant_id.clone(),
                role: ident.role,
                last_used: now,
                server: Arc::clone(&srv),
                stream_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            },
        );
        Ok((sid, srv))
    }

    fn remove(&self, sid: &str, ident: &TodoBearerIdentity) -> Result<bool, TodoHubError> {
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(sess) = map.get(sid) {
            if sess.grant_id != ident.grant_id || sess.role != ident.role {
                return Err(TodoHubError::Forbidden);
            }
        }
        let removed = map.remove(sid).is_some();
        self.changes.send_replace(());
        Ok(removed)
    }
}

/// Mount `/mcp/todo`, OAuth 2.1 discovery & PKCE routes, and operator management endpoints.
pub fn router(state: WebState) -> Router<WebState> {
    Router::new()
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp/todo",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(authorization_server_metadata),
        )
        .route("/oauth/register", post(register_client_handler))
        .route(
            "/oauth/authorize",
            get(authorize_get_handler).post(authorize_post_handler),
        )
        .route("/oauth/token", post(token_handler))
        .route("/oauth/revoke", post(revoke_handler))
        .route(
            "/mcp/todo",
            post(todo_mcp_post_handler)
                .get(todo_mcp_get_handler)
                .delete(todo_mcp_delete_handler),
        )
        .route("/api/mcp/todo/status", get(todo_mcp_status_handler))
        .route("/api/mcp/todo/config", post(todo_mcp_config_handler))
        .route("/api/mcp/tunnel/status", get(tunnel_status_handler))
        .route("/api/mcp/tunnel/control", post(tunnel_control_handler))
        .route_layer(axum::middleware::from_fn_with_state(state, transport_guard))
}

async fn transport_guard(
    State(state): State<WebState>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    use super::proxy_proto::{is_trusted_proxy, RequestProvenance};
    let provenance = request.extensions().get::<RequestProvenance>().copied();
    if !provenance.is_some_and(|p| is_trusted_proxy(p.peer_ip, &state.trusted_proxies)) {
        request.headers_mut().remove("x-forwarded-proto");
    }
    let origin_valid = request.headers().get(header::ORIGIN).is_none_or(|origin| {
        origin
            .to_str()
            .ok()
            .and_then(|value| reqwest::Url::parse(value).ok())
            .is_some_and(|origin| {
                origin.origin().ascii_serialization() == request_origin(&state, request.headers())
            })
    });
    if !origin_valid || !state.is_allowed_listener_host_for(request.headers(), provenance) {
        return (StatusCode::FORBIDDEN, "Invalid request Origin or Host.").into_response();
    }
    if request.uri().path() == "/mcp/todo"
        && request
            .headers()
            .get("mcp-protocol-version")
            .is_some_and(|version| !matches!(version.to_str(), Ok("2025-03-26" | "2025-06-18")))
    {
        return (StatusCode::BAD_REQUEST, "Unsupported MCP protocol version.").into_response();
    }
    next.run(request).await
}

fn unauthorized_mcp_response(state: &WebState, headers: &HeaderMap) -> Response {
    let origin = request_origin(state, headers);
    let challenge = format!(
        "Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource\", scope=\"{}\"",
        SUPPORTED_SCOPES.join(" ")
    );
    let mut resp = (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": {
                "code": -32001,
                "message": "Todo MCP Bearer authentication required."
            }
        })),
    )
        .into_response();
    if let Ok(hv) = HeaderValue::from_str(&challenge) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, hv);
    }
    resp
}

/// Authenticate `/mcp/todo` strictly via `Authorization: Bearer` (never browser cookies!).
fn verify_todo_mcp_bearer(state: &WebState, headers: &HeaderMap) -> Option<TodoBearerIdentity> {
    let raw = extract_bearer(headers)?;
    let origin = request_origin(state, headers);
    let expected_resource = format!("{origin}/mcp/todo");
    if let Some(grant) = state
        .todo_mcp
        .oauth
        .verify_access_token(raw, &expected_resource)
    {
        return Some(TodoBearerIdentity {
            grant_id: grant.grant_id,
            role: grant.role,
            client_name: grant.client_name,
            lock_client_name: true,
            expires_unix: Some(grant.expires_unix),
        });
    }
    // Allow explicit local operator/viewer Bearer token (e.g. loopback CLI or local HTTP tunnel target).
    let role = state.auth.verify_token(raw)?;
    Some(TodoBearerIdentity {
        grant_id: format!("local-token-{}", role.as_str()),
        role: match role {
            Role::Operator => TodoMcpRole::Operator,
            Role::Viewer => TodoMcpRole::Viewer,
        },
        client_name: "backmux-local".into(),
        lock_client_name: false,
        expires_unix: None,
    })
}

async fn todo_mcp_post_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let cfg = WebConfigFile::load(&state.store_dir);
    if !cfg.todo_mcp_enabled {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32004, "message": "Todo MCP HTTP endpoint is disabled."}})),
        )
            .into_response();
    }
    let Some(ident) = verify_todo_mcp_bearer(&state, &headers) else {
        return unauthorized_mcp_response(&state, &headers);
    };
    if body.len() > MAX_TODO_MCP_BODY_BYTES {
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
            .todo_mcp
            .get_or_create(&st, &cfg, &ident, header_sid.as_deref())?;
        let mut guard = srv.lock().unwrap_or_else(|p| p.into_inner());
        let reply = guard.handle_json_rpc_value(val);
        Ok::<(String, Option<Value>), TodoHubError>((sid, reply))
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
        Ok(Err(TodoHubError::NotFound)) => (StatusCode::NOT_FOUND, "MCP session expired or terminated.").into_response(),
        Ok(Err(TodoHubError::Forbidden)) => (
            StatusCode::FORBIDDEN,
            Json(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32003, "message": "MCP session belongs to a different OAuth grant or role."}})),
        )
            .into_response(),
        Ok(Err(TodoHubError::Internal(e))) => (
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

#[path = "mcp_todo_stream.rs"]
mod stream;
use stream::todo_mcp_get_handler;

async fn todo_mcp_delete_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let Some(ident) = verify_todo_mcp_bearer(&state, &headers) else {
        return unauthorized_mcp_response(&state, &headers);
    };
    if let Some(sid) = headers
        .get(MCP_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
    {
        match state.todo_mcp.remove(sid, &ident) {
            Ok(true) => {}
            Ok(false) => return StatusCode::NOT_FOUND.into_response(),
            Err(_) => {
                return (
                    StatusCode::FORBIDDEN,
                    "MCP session belongs to a different grant.",
                )
                    .into_response()
            }
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

#[path = "mcp_todo_manage.rs"]
mod management;
use management::{
    todo_mcp_config_handler, todo_mcp_status_handler, tunnel_control_handler, tunnel_status_handler,
};
