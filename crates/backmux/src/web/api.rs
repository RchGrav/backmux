//! HTTP routes for Backmux Todo web UI, authentication, API dispatch, git diff, and player.
use super::auth::{action_allowed, check_same_origin, extract_cookie, open_role_host, AuthStore, Role, SESSION_COOKIE};
use super::events::EventHub;
use super::ui_html;
use crate::api;
use crate::project::Project;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path as FsPath, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use th::rec::file::Recording;
use th::rec::html::{Export, HtmlOptions, Theme, HTML_CTRL_ALL, HTML_STREAM};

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
        .route("/", get(serve_index))
        .route("/app.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/assets/mono.ttf", get(serve_mono_font))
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
        .route("/api/cord/register", post(super::cord_ws::register_cord_handler))
        .route("/api/cord/list", get(super::cord_ws::list_cords_handler))
        .route("/api/cord/{session_id}/tombstone", post(super::cord_ws::tombstone_cord_handler))
        .route("/ws/cord/{session_id}", get(super::cord_ws::cord_ws_handler))
        .route("/ws", get(super::ws::ws_handler));
    #[cfg(feature = "ai")]
    let router = router
        .route("/api/mcp/key", post(super::mcp_http::mint_mcp_key_handler))
        .route(
            "/mcp",
            post(super::mcp_http::mcp_post_handler)
                .get(super::mcp_http::mcp_get_handler)
                .delete(super::mcp_http::mcp_delete_handler),
        );
    router.with_state(state)
}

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
    let cookie = format!("{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Strict{secure}");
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

#[derive(Deserialize)]
struct GitDiffQuery {
    workspace: Option<String>,
    #[serde(default)]
    base: Option<String>,
}

async fn handle_git_diff(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(q): Query<GitDiffQuery>,
) -> Response {
    if state.auth.session_role(&headers).is_none() {
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "Sign in required."}))).into_response();
    }
    let root = q
        .workspace
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .unwrap_or_else(|| state.project_root.clone());
    let base = q
        .base
        .filter(|b| !b.is_empty() && !b.starts_with('-') && b.len() <= 128)
        .unwrap_or_else(|| state.integration_branch.clone());
    // Restrict workspace lookup to the project root or a recognized Git checkout.
    if !is_safe_git_dir(&root, &state.project_root) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Workspace path is outside permitted git checkouts."})),
        )
            .into_response();
    }
    let res = tokio::task::spawn_blocking(move || read_git_diff(&root, &base)).await;
    match res {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))).into_response(),
    }
}

fn is_safe_git_dir(candidate: &FsPath, project_root: &FsPath) -> bool {
    let Ok(cand) = candidate.canonicalize() else {
        return false;
    };
    let Ok(proj) = project_root.canonicalize() else {
        return false;
    };
    if cand == proj || cand.starts_with(&proj) {
        return true;
    }
    cand.join(".git").exists() && cand.to_str().is_some_and(|s| s.contains("BM-"))
}

fn read_git_diff(repo: &FsPath, base: &str) -> Result<Value, String> {
    let range = format!("{base}...HEAD");
    let diff_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["diff", "--no-color", "--stat=120", &range])
        .output()
        .map_err(|e| format!("git diff --stat failed: {e}"))?;
    let patch_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["diff", "--no-color", &range])
        .output()
        .map_err(|e| format!("git diff failed: {e}"))?;
    let branch_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["branch", "--show-current"])
        .output()
        .ok();
    let head_out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok();

    let (stat, patch, source) = if patch_out.status.success() {
        (
            String::from_utf8_lossy(&diff_out.stdout).to_string(),
            String::from_utf8_lossy(&patch_out.stdout).to_string(),
            range,
        )
    } else {
        let wt_stat = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["diff", "--no-color", "--stat=120", "HEAD"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let wt_patch = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["diff", "--no-color", "HEAD"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        (wt_stat, wt_patch, "HEAD (working tree)".into())
    };
    const MAX_PATCH: usize = 256 * 1024;
    let truncated = patch.len() > MAX_PATCH;
    let patch = if truncated {
        patch[..MAX_PATCH].to_string()
    } else {
        patch
    };
    Ok(json!({
        "repo": repo.display().to_string(),
        "source": source,
        "branch": branch_out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
        "head": head_out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()),
        "stat": stat,
        "diff": patch,
        "truncated": truncated,
    }))
}

#[derive(Deserialize)]
struct PlayerQuery {
    at_ms: Option<u64>,
}

async fn handle_recording_player(
    State(state): State<WebState>,
    headers: HeaderMap,
    Path((target, run)): Path<(String, u64)>,
    Query(q): Query<PlayerQuery>,
) -> Response {
    // Raw TH6 chunks contain unmasked terminal cells: require operator role.
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (
            StatusCode::FORBIDDEN,
            "Full recording HTML player requires an operator session; viewers may use masked frame reconstruction.",
        )
            .into_response();
    }
    if target.is_empty() || !target.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
        return (StatusCode::BAD_REQUEST, "Invalid recording target identifier.").into_response();
    }
    let store = state.store_dir.clone();
    let at_ms = q.at_ms;
    let res = tokio::task::spawn_blocking(move || export_run_player(&store, &target, run, at_ms)).await;
    match res {
        Ok(Ok(html)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            html,
        )
            .into_response(),
        Ok(Err(e)) => (StatusCode::NOT_FOUND, e).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

fn export_run_player(store: &FsPath, target: &str, run: u64, at_ms: Option<u64>) -> Result<String, String> {
    if let Some(res) = super::cord_ws::try_export_cord_html(store, target, run) {
        return res;
    }
    let candidates = [
        store.join("runs").join(target).join(format!("run-{run}.th6")),
        store.join(format!("{target}.th6")),
        store.join("logs").join(format!("{target}.th6")),
    ];
    let Some(base) = candidates.into_iter().find(|p| p.exists()) else {
        return Err(format!("Recording not found for {target} run {run}."));
    };
    let mut closing = base.as_os_str().to_owned();
    closing.push(".closing");
    let closing = PathBuf::from(closing);
    let mut tail = base.as_os_str().to_owned();
    tail.push(".tail");
    let tail = PathBuf::from(tail);
    let file = std::fs::File::open(&base).map_err(|e| format!("Failed to open recording: {e}"))?;
    let closing_bytes = closing.exists().then(|| std::fs::read(&closing).ok()).flatten();
    let tail_bytes = tail.exists().then(|| std::fs::read(&tail).ok()).flatten();
    let mut rec = Recording::from_file(
        file,
        closing_bytes.as_deref(),
        tail_bytes.as_deref(),
    )
    .map_err(|e| format!("Failed to read recording: {e:?}"))?;
    let mut out = Vec::new();
    let title = format!("{target} · run {run}");
    let export = Export {
        title: &title,
        theme: &Theme::default(),
        range_ns: None,
        level: None,
        page: true,
        crt: false,
        cols: None,
        progress: None,
    };
    let opts = HtmlOptions {
        controls: HTML_CTRL_ALL | HTML_STREAM,
        ..Default::default()
    };
    rec.export_html_with_options(&export, &opts, &mut out)
        .map_err(|e| format!("Failed to export player HTML: {e:?}"))?;
    let mut html = String::from_utf8(out).map_err(|e| format!("Player HTML UTF-8 error: {e}"))?;
    if let Some(ms) = at_ms.filter(|&v| v > 0) {
        let seek_js = format!(
            "<script>window.addEventListener('DOMContentLoaded',()=>{{const s=document.querySelector('[data-scrub]');if(s){{s.value=String(Math.min(Number(s.max)||0,{ms}/1000));s.dispatchEvent(new Event('input',{{bubbles:true}}));}}}});</script>"
        );
        if let Some(pos) = html.rfind("</body>") {
            html.insert_str(pos, &seek_js);
        } else {
            html.push_str(&seek_js);
        }
    }
    Ok(html)
}
