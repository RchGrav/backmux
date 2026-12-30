//! HTTP routes for Backmux Todo web UI, authentication, API dispatch, git diff, and player.
use super::api_extra::{
    call_scoped_role_host, handle_git_diff, handle_recording_player, resolve_action_project,
};
use super::auth::{
    action_allowed, check_same_origin, extract_cookie,
    is_agent_approval_blocked, is_step_up_action, is_valid_loopback_host,
    AuthOrigin, AuthStore, Role, SESSION_COOKIE, SESSION_TTL_SECS,
};
#[cfg(feature = "ai")]
use super::auth::can_auto_bootstrap_loopback;
use super::auth_config::{AuthConfigHandle, TlsProvenance, TlsProvenanceCell};
use super::auth_handlers::AuthHandlersState;
use super::events::EventHub;
use super::proxy_proto::RequestProvenance;
#[cfg(feature = "ai")]
use super::ui_html;
use crate::api;
use crate::project::Project;
#[cfg(feature = "ai")]
use axum::extract::Extension;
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
    pub auth_config: AuthConfigHandle,
    pub auth_rt: Arc<AuthHandlersState>,
    pub pair_rt: Arc<super::pairing_http::PairingRuntime>,
    pub events: Arc<EventHub>,
    pub operator_host: Arc<Mutex<Option<api::Host>>>,
    pub viewer_host: Arc<Mutex<Option<api::Host>>>,
    pub scoped_hosts: Arc<Mutex<std::collections::HashMap<(Role, PathBuf), api::Host>>>,
    pub secure_cookies: bool,
    pub trusted_proxies: Vec<std::net::IpAddr>,
    pub tls_active: bool,
    pub listener_is_loopback: bool,
    pub proxy_protocol: bool,
    pub allowed_domains: Vec<String>,
    pub tls_provenance: TlsProvenanceCell,
    pub acme_ca_cert: Option<PathBuf>,
    pub status: Arc<super::state::StatusTracker>,
    pub acme_renew: Arc<tokio::sync::Notify>,
    pub cords: Arc<super::cord_ws::CordRegistry>,
    pub terms: Arc<super::term_ws::TermHub>,
    #[cfg(feature = "ai")]
    pub mcp_hub: Arc<super::mcp_http::McpHttpHub>,
    #[cfg(feature = "ai")]
    pub todo_mcp: Arc<super::mcp_todo_http::TodoMcpHttpState>,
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
        #[cfg(feature = "ai")]
        let todo_mcp = super::mcp_todo_http::TodoMcpHttpState::new(&store_dir);
        let auth_config = AuthConfigHandle::load(&store_dir);
        let tls_provenance = TlsProvenanceCell::new(if tls_active {
            TlsProvenance::VerifiedAcmeOrManual
        } else {
            TlsProvenance::PlainHttp
        });
        Self {
            store_dir,
            project_root,
            project_name,
            integration_branch,
            store_scope,
            auth,
            auth_config,
            auth_rt: AuthHandlersState::new(),
            pair_rt: Arc::new(super::pairing_http::PairingRuntime::default()),
            events,
            operator_host: Arc::new(Mutex::new(None)),
            viewer_host: Arc::new(Mutex::new(None)),
            scoped_hosts: Arc::new(Mutex::new(std::collections::HashMap::new())),
            secure_cookies,
            trusted_proxies,
            tls_active,
            listener_is_loopback: false,
            proxy_protocol: false,
            allowed_domains: Vec::new(),
            tls_provenance,
            acme_ca_cert: None,
            status,
            acme_renew,
            cords,
            terms,
            #[cfg(feature = "ai")]
            mcp_hub: super::mcp_http::McpHttpHub::new(),
            #[cfg(feature = "ai")]
            todo_mcp,
        }
    }

    pub fn with_listener_policy(
        mut self,
        listener_is_loopback: bool,
        proxy_protocol: bool,
        allowed_domains: Vec<String>,
        tls_provenance: TlsProvenanceCell,
        acme_ca_cert: Option<PathBuf>,
    ) -> Self {
        self.listener_is_loopback = listener_is_loopback;
        self.proxy_protocol = proxy_protocol;
        self.allowed_domains = allowed_domains;
        self.tls_provenance = tls_provenance;
        self.acme_ca_cert = acme_ca_cert;
        self
    }

    pub fn is_allowed_listener_host_for(
        &self,
        headers: &HeaderMap,
        prov: Option<RequestProvenance>,
    ) -> bool {
        let is_lo = prov.map_or(self.listener_is_loopback, |p| p.listener_is_loopback);
        let proxied = prov.map_or(self.proxy_protocol, |p| p.proxy_enabled);
        if !is_lo || proxied {
            return true;
        }
        if is_valid_loopback_host(headers) {
            return true;
        }
        let Some(raw) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let host = super::auth::extract_host_only(raw);
        self.allowed_domains.iter().any(|d| d.eq_ignore_ascii_case(host))
    }

    pub fn is_allowed_listener_host(&self, headers: &HeaderMap) -> bool {
        self.is_allowed_listener_host_for(headers, None)
    }

    pub fn call_action(&self, role: Role, action: &str, args: Value, background: Option<bool>) -> ActionCallResult {
        self.call_action_for_project(role, action, args, background, None)
    }

    pub fn call_action_for_project(
        &self,
        role: Role,
        action: &str,
        args: Value,
        background: Option<bool>,
        project: Option<&str>,
    ) -> ActionCallResult {
        if !action_allowed(role, action) {
            return Err((
                StatusCode::FORBIDDEN,
                format!(
                    "Role '{}' cannot run '{action}'. Sign in with an operator token or use the local Backmux terminal.",
                    role.as_str()
                ),
            ));
        }
        if action == "remote.list" {
            // Keep the remote verb out of reusable role hosts. This short-lived
            // client only reads the registry. Never return launch commands or
            // the CLI transcript, which may contain private connection details.
            if args != json!({}) {
                return Err((StatusCode::BAD_REQUEST, "remote.list takes no options.".into()));
            }
            let mut host = api::Host::open(api::Config {
                session_id: format!("web-machines-{}", role.as_str()),
                store_dir: self.store_dir.clone(),
                vault_path: Some(self.store_dir.join("vault")),
                control: true,
                verbs: vec!["remote".into()],
                ..Default::default()
            }).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
            let list = host.machine_registry(api::MachineAction::List)
                .map_err(|_| (StatusCode::SERVICE_UNAVAILABLE, "Cannot read saved machines.".into()))?;
            let rows: Vec<_> = list.machines.into_iter().map(|m| json!({
                "machine": m.machine, "cached_probe": m.cached_probe,
                "link_enabled": m.link_enabled, "link_status": m.link_status,
            })).collect();
            return Ok((json!({"status":"ok", "data":{"machines":rows}}), None));
        }
        let (target_root, cleaned_args) = resolve_action_project(self, action, args, project)?;
        let bg = if action == "todo.run" {
            Some(true)
        } else {
            background
        };
        call_scoped_role_host(self, role, &target_root, action, cleaned_args, bg)
    }
}

pub fn build_app_router(state: WebState) -> Router {
    let router = Router::new()
        .route("/", get(super::term_ui::serve_terminal_index))
        .route("/desktop.js", get(super::term_ui::desktop_module))
        .route("/app.css", get(serve_css))
        .route("/app.js", get(serve_js))
        .route("/spake2.js", get(super::auth_handlers::serve_spake2_js))
        .route("/ca.pem", get(super::auth_handlers::serve_lan_ca_pem))
        .route("/pair", get(super::pairing_http::serve_pair_page))
        .route("/api/pair/info", get(super::pairing_http::pair_info_handler))
        .route("/api/pair/spake2/start", post(super::pairing_http::pair_spake2_start_handler))
        .route("/api/pair/spake2/finish", post(super::pairing_http::pair_spake2_finish_handler))
        .route("/api/pair/reconnect", post(super::pairing_http::pair_reconnect_handler))
        .route("/api/pair/devices", get(super::pairing_http::pair_devices_handler))
        .route("/api/pair/revoke", post(super::pairing_http::pair_revoke_handler))
        .route("/assets/mono.ttf", get(serve_mono_font))
        .route("/favicon.ico", get(|| async { StatusCode::NO_CONTENT }))
        .route("/healthz", get(serve_healthz))
        .route("/api/auth/session", get(auth_session))
        .route("/api/auth/methods", get(super::auth_handlers::auth_methods_handler))
        .route("/api/auth/spake2/start", post(super::auth_handlers::spake2_start_handler))
        .route("/api/auth/spake2/finish", post(super::auth_handlers::spake2_finish_handler))
        .route("/api/auth/oauth/start", get(super::auth_handlers::oauth_start_handler))
        .route("/api/auth/oauth/callback", get(super::auth_handlers::oauth_callback_handler))
        .route("/api/auth/webauthn/register/start", post(super::auth_handlers::webauthn_reg_start_handler))
        .route("/api/auth/webauthn/register/finish", post(super::auth_handlers::webauthn_reg_finish_handler))
        .route("/api/auth/webauthn/login/start", post(super::auth_handlers::webauthn_login_start_handler))
        .route("/api/auth/webauthn/login/finish", post(super::auth_handlers::webauthn_login_finish_handler))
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
        .route("/api/terminal/{target}/behavior", get(super::term_behavior::behavior_handler))
        .route("/ws/terminal/{target}", get(super::term_ws::terminal_ws_handler))
        .route("/api/cord/register", post(super::cord_ws::register_cord_handler))
        .route("/api/cord/list", get(super::cord_ws::list_cords_handler))
        .route("/api/cord/{session_id}/tombstone", post(super::cord_ws::tombstone_cord_handler))
        .route("/ws/cord/{session_id}", get(super::cord_ws::cord_ws_handler))
        .route("/api/peer/join", post(super::peer_ws::peer_join_handler))
        .route("/api/peer/join/{request_id}", get(super::peer_ws::peer_join_status_handler))
        .route("/ws/peer", get(super::peer_ws::peer_ws_handler))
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
        )
        .merge(super::mcp_todo_http::router(state.clone()));
    router.with_state(state)
}

#[cfg(feature = "ai")]
async fn serve_index(
    State(state): State<WebState>,
    prov_ext: Option<Extension<RequestProvenance>>,
    headers: HeaderMap,
) -> Response {
    let prov = prov_ext.map(|e| e.0);
    if !state.is_allowed_listener_host_for(&headers, prov) {
        return (StatusCode::FORBIDDEN, "Invalid Host header on loopback listener.").into_response();
    }
    let mut set_cookie: Option<String> = None;
    if state.auth.session_role(&headers).is_none()
        && can_auto_bootstrap_loopback(
            prov.map_or(state.listener_is_loopback, |p| p.listener_is_loopback),
            prov.map_or(state.proxy_protocol, |p| p.proxy_enabled),
            prov.map(|p| p.peer_ip),
            prov.map(|p| p.client_ip),
            &headers,
        )
    {
        let (sid, _csrf) = state.auth.create_session_with_origin(Role::Operator, AuthOrigin::LoopbackAuto);
        let secure = if state.secure_cookies && !prov.is_some_and(|p| p.listener_is_loopback) { "; Secure" } else { "" };
        set_cookie = Some(format!(
            "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}{secure}"
        ));
    }
    let mut resp = (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        ],
        Html(ui_html::INDEX_HTML),
    )
        .into_response();
    if let Some(c) = set_cookie {
        if let Ok(hv) = header::HeaderValue::from_str(&c) {
            resp.headers_mut().append(header::SET_COOKIE, hv);
        }
    }
    resp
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
        "{}\n{}\n{}\n{}\n{}\n{}\n",
        super::ui_js_core::JS_CORE,
        super::ui_js_auth::JS_AUTH,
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
    let details = state.auth.session_details(&headers);
    Json(json!({
        "authenticated": details.is_some(),
        "role": details.as_ref().map(|d| d.0.as_str()),
        "auth_origin": details.as_ref().map(|d| d.1.as_str()),
        "csrf_token": details.as_ref().map(|d| d.2.as_str()).filter(|s| !s.is_empty()),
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
    #[serde(default)]
    project: Option<String>,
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
    let Some((role, origin, _)) = state.auth.session_details(&headers) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"status": "error", "error": "Sign in required."})),
        )
            .into_response();
    };
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"status": "error", "error": msg})),
        )
            .into_response();
    }
    let args = if req.arguments.is_null() {
        json!({})
    } else {
        req.arguments
    };
    if origin == AuthOrigin::LoopbackAuto && is_step_up_action(&req.action, &args) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"status": "error", "error": "Step-up authentication required (sign in with password or run via local CLI)."})),
        )
            .into_response();
    }
    if is_agent_approval_blocked(&headers, &req.action, &args) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"status": "error", "error": "Agent callers cannot approve Human Review items."})),
        )
            .into_response();
    }
    let action_name = req.action.clone();
    let req_project = req.project.clone();
    let st = state.clone();
    let res = tokio::task::spawn_blocking(move || {
        st.call_action_for_project(role, &action_name, args, req.background, req_project.as_deref())
    })
    .await;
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

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;

