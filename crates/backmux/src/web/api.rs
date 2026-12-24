//! HTTP routes for Backmux Todo web UI, authentication, API dispatch, git diff, and player.
use super::api_extra::{handle_git_diff, handle_recording_player};
use super::auth::{
    action_allowed, check_same_origin, extract_cookie, open_role_host, AuthStore, Role,
    SESSION_COOKIE, SESSION_TTL_SECS,
};
use super::events::EventHub;
#[cfg(feature = "ai")]
use super::ui_html;
use crate::api;
use crate::project::Project;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
#[cfg(feature = "ai")]
use axum::response::Html;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Shared application state served across HTTP/1.1, HTTP/2, and WebSocket handlers.
#[derive(Clone)]
pub struct WebState {
    pub store_dir: PathBuf,
    pub project_root: PathBuf,
    pub project_name: String,
    pub integration_branch: String,
    pub store_scope: String,
    pub auth: Arc<AuthStore>,
    pub events: Arc<EventHub>,
    pub operator_host: Arc<Mutex<Option<api::Host>>>,
    pub viewer_host: Arc<Mutex<Option<api::Host>>>,
    pub secure_cookies: bool,
    pub trusted_proxies: Vec<std::net::IpAddr>,
    pub tls_active: bool,
    pub status: Arc<super::state::StatusTracker>,
    pub acme_renew: Arc<tokio::sync::Notify>,
    pub cords: Arc<super::cord_ws::CordRegistry>,
    pub terms: Arc<super::term_ws::TermHub>,
    #[cfg(feature = "ai")]
    pub mcp_hub: Arc<super::mcp_http::McpHttpHub>,
}

pub type ActionCallResult = Result<(Value, Option<Vec<u8>>), (StatusCode, String)>;

impl WebState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store_dir: PathBuf,
        project_root: PathBuf,
        auth: Arc<AuthStore>,
        events: Arc<EventHub>,
        secure_cookies: bool,
        trusted_proxies: Vec<std::net::IpAddr>,
        tls_active: bool,
        status: Arc<super::state::StatusTracker>,
        acme_renew: Arc<tokio::sync::Notify>,
    ) -> Self {
        let proj = Project::resolve(&project_root);
        let integration_branch = Project::integration_branch(&project_root)
            .ok()
            .flatten()
            .unwrap_or_else(|| "dev".into());
        let store_scope = proj.as_ref().map(|p| p.scope.clone()).unwrap_or_default();
        let project_name = project_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project")
            .to_string();
        let cords = super::cord_ws::CordRegistry::new(&store_dir);
        let terms = super::term_ws::TermHub::new(&store_dir);
        Self {
            store_dir,
            project_root,
            project_name,
            integration_branch,
            store_scope,
            auth,
            events,
            operator_host: Arc::new(Mutex::new(None)),
            viewer_host: Arc::new(Mutex::new(None)),
            secure_cookies,
            trusted_proxies,
            tls_active,
            status,
            acme_renew,
            cords,
            terms,
            #[cfg(feature = "ai")]
            mcp_hub: super::mcp_http::McpHttpHub::new(),
        }
    }

    pub fn call_action(&self, role: Role, action: &str, args: Value, background: Option<bool>) -> ActionCallResult {
        if !action_allowed(role, action) {
            return Err((
                StatusCode::FORBIDDEN,
                format!(
                    "Role '{}' cannot run '{action}'. Sign in with an operator token or use the local Backmux terminal.",
                    role.as_str()
                ),
            ));
        }
        let host_arc = match role {
            Role::Operator => Arc::clone(&self.operator_host),
            Role::Viewer => Arc::clone(&self.viewer_host),
        };
        let mut guard = host_arc.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_none() {
            let h = open_role_host(role, &self.store_dir, &self.project_root)
                .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
            *guard = Some(h);
        }
        let host = guard.as_mut().unwrap();
        let bg = if action == "todo.run" {
            Some(true)
        } else {
            background
        };
        match host.call(action, args, bg) {
            Ok(reply) => Ok((reply.body, reply.image.map(|b| b.to_vec()))),
            Err(err) => Err((StatusCode::BAD_REQUEST, format!("{err:?}"))),
        }
    }
}

pub fn build_app_router(state: WebState) -> Router {
    let router = Router::new()
        .route("/", get(super::term_ui::serve_terminal_index))
        .route("/app.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/assets/mono.ttf", get(serve_mono_font))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/healthz", get(serve_healthz))
        .route("/api/auth/session", get(auth_session))
        .route("/api/auth/login", post(auth_login))
        .route("/api/auth/exchange", post(auth_exchange))
        .route("/api/auth/mint-code", post(super::manage::mint_code_handler))
        .route("/api/auth/logout", post(auth_logout))
        .route("/api/acme/renew", post(super::manage::acme_renew_handler))
        .route("/api/web/status", get(super::manage::web_status_handler))
        .route("/api/action", post(handle_action))
        .route("/api/git/diff", get(handle_git_diff))
        .route("/api/recording/{target}/{run}/player", get(handle_recording_player))
        .route("/api/terminals", get(super::term_ws::list_terminals_handler).post(super::term_ws::create_terminal_handler))
        .route("/api/terminal/{target}/search", get(super::term_ws::search_terminal_handler))
        .route("/api/terminal/{target}/export", get(super::term_ws::export_terminal_handler))
        .route("/ws/terminal/{target}", get(super::term_ws::terminal_ws_handler))
        .route("/api/cord/register", post(super::cord_ws::register_cord_handler))
        .route("/api/cord/list", get(super::cord_ws::list_cords_handler))
        .route("/api/cord/{session_id}/tombstone", post(super::cord_ws::tombstone_cord_handler))
        .route("/ws/cord/{session_id}", get(super::cord_ws::cord_ws_handler))
        .route("/ws", get(super::ws::ws_handler));
    #[cfg(feature = "ai")]
    let router = router
        .route("/board", get(serve_index))
        .route("/api/chat/history/manage", post(super::chat_admin::handle))
        .route("/api/mcp/key", post(super::mcp_http::mint_mcp_key_handler))
        .route(
            "/mcp",
            post(super::mcp_http::mcp_post_handler)
                .get(super::mcp_http::mcp_get_handler)
                .delete(super::mcp_http::mcp_delete_handler),
        );
    router.with_state(state)
}

#[cfg(feature = "ai")]
async fn serve_index() -> impl IntoResponse {
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        ],
        Html(ui_html::INDEX_HTML),
    )
}

async fn serve_css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        super::ui_css::APP_CSS,
    )
}

async fn serve_mono_font() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "font/ttf"),
            (header::CACHE_CONTROL, "public, max-age=86400"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        crate::font::mono_ttf(),
    )
}

async fn serve_js() -> impl IntoResponse {
    let body = format!(
        "{}\n{}\n{}\n{}\n{}\n",
        super::ui_js_core::JS_CORE,
        super::ui_js_extra::JS_EXTRA,
        super::ui_js_today_review::JS_TODAY_REVIEW,
        super::ui_js_chat::JS_CHAT,
        super::ui_js_live_issues::JS_LIVE_ISSUES,
    );
    (
        [
            (header::CONTENT_TYPE, "application/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        body,
    )
}

async fn serve_healthz(State(state): State<WebState>) -> impl IntoResponse {
    Json(json!({
        "ok": true,
        "tls": state.tls_active,
        "seq": state.events.current_seq(),
        "project": state.project_name,
    }))
}

async fn auth_session(State(state): State<WebState>, headers: HeaderMap) -> impl IntoResponse {
    let role = state.auth.session_role(&headers);
    Json(json!({
        "authenticated": role.is_some(),
        "role": role.map(Role::as_str),
        "project": state.project_name,
        "project_root": state.project_root.display().to_string(),
        "integration_branch": state.integration_branch,
        "store_scope": state.store_scope,
        "seq": state.events.current_seq(),
        "tls": state.tls_active,
    }))
}

#[derive(Deserialize)]
struct LoginReq {
    token: String,
}

#[derive(Deserialize)]
struct ExchangeReq {
    code: String,
}

fn session_cookie_response(state: &WebState, role: Role) -> Response {
    let sid = state.auth.create_session(role);
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let cookie = format!(
        "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Strict; Max-Age={SESSION_TTL_SECS}{secure}"
    );
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({"ok": true, "role": role.as_str()})),
    )
        .into_response()
}

async fn auth_login(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<LoginReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": "Cross-origin sign-in rejected."})),
        )
            .into_response();
    }
    let Some(role) = state.auth.verify_token(&req.token) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Invalid access token."})),
        )
            .into_response();
    };
    session_cookie_response(&state, role)
}

async fn auth_exchange(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<ExchangeReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": "Cross-origin sign-in rejected."})),
        )
            .into_response();
    }
    let Some(role) = state.auth.redeem_exchange_code(&req.code) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "One-time sign-in link expired or was already used."})),
        )
            .into_response();
    };
    session_cookie_response(&state, role)
}

async fn auth_logout(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if !check_same_origin(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"ok": false}))).into_response();
    }
    if let Some(sid) = extract_cookie(&headers, SESSION_COOKIE) {
        state.auth.revoke_session(sid);
    }
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let cookie = format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}");
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({"ok": true})),
    )
        .into_response()
}

#[derive(Deserialize)]
struct ActionReq {
    action: String,
    #[serde(default)]
    arguments: Value,
    #[serde(default)]
    background: Option<bool>,
}

async fn handle_action(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<ActionReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"status": "error", "error": "Cross-origin action rejected."})),
        )
            .into_response();
    }
    let Some(role) = state.auth.session_role(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"status": "error", "error": "Sign in required."})),
        )
            .into_response();
    };
    let args = if req.arguments.is_null() {
        json!({})
    } else {
        req.arguments
    };
    let action_name = req.action.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || st.call_action(role, &action_name, args, req.background)).await;
    match res {
        Ok(Ok((body, image))) => {
            let mut out = body;
            if let Some(bytes) = image {
                if let Some(obj) = out.as_object_mut() {
                    obj.insert(
                        "image_base64".into(),
                        Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)),
                    );
                }
            }
            if let Some(obj) = out.as_object_mut() {
                obj.insert("seq".into(), Value::from(state.events.current_seq()));
            }
            (StatusCode::OK, Json(out)).into_response()
        }
        Ok(Err((code, msg))) => (code, Json(json!({"status": "error", "error": msg}))).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"status": "error", "error": format!("Action worker failed: {e}")})),
        )
            .into_response(),
    }
}

