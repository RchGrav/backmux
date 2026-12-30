//! HTTP handlers for `/ca.pem`, `/spake2.js`, `/api/auth/methods`,
//! `/api/auth/spake2/{start,finish}`, `/api/auth/oauth/{start,callback}`,
//! and `/api/auth/webauthn/{register,login}/{start,finish}`.
use super::api::WebState;
use super::auth::{
    check_same_origin, extract_cookie, extract_host_only, random_hex_32, AuthOrigin, Role,
    SESSION_COOKIE, SESSION_TTL_SECS,
};
use super::auth_config::Fido2Mode;
use super::lan_ca::lan_ca_paths;
use super::oauth_oidc::{self, OAUTH_STATE_COOKIE};
use super::proxy_proto::ClientAddr;
use super::spake2p::{self, ServerChallenge};
use super::webauthn::{self, WebAuthnHub};
use axum::extract::{Extension, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use rand::RngCore;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SPAKE_CHAL_TTL: Duration = Duration::from_secs(60);
const RATE_WINDOW: Duration = Duration::from_secs(60);
const RATE_MAX_FAILS: usize = 5;

struct PendingSpake {
    ch: ServerChallenge,
    expires_at: Instant,
}

/// Shared runtime state for Phase 1 authentication endpoints.
pub struct AuthHandlersState {
    spake_challenges: Mutex<HashMap<String, PendingSpake>>,
    failures: Mutex<HashMap<String, Vec<Instant>>>,
    oauth_cookie_key: [u8; 32],
    pub webauthn: WebAuthnHub,
}

impl AuthHandlersState {
    pub fn new() -> Arc<Self> {
        let mut oauth_cookie_key = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut oauth_cookie_key);
        Arc::new(Self {
            spake_challenges: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            oauth_cookie_key,
            webauthn: WebAuthnHub::default(),
        })
    }

    pub(super) fn is_rate_limited_for(&self, key: &str) -> bool {
        self.is_rate_limited(key)
    }

    pub(super) fn record_failure_for(&self, key: &str) {
        self.record_failure(key);
    }

    pub(super) fn clear_failures_for(&self, key: &str) {
        self.clear_failures(key);
    }

    fn is_rate_limited(&self, key: &str) -> bool {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let entries = map.entry(key.to_string()).or_default();
        entries.retain(|t| now.duration_since(*t) < RATE_WINDOW);
        entries.len() >= RATE_MAX_FAILS
    }

    fn record_failure(&self, key: &str) {
        let mut map = self.failures.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let entries = map.entry(key.to_string()).or_default();
        entries.retain(|t| now.duration_since(*t) < RATE_WINDOW);
        entries.push(now);
    }

    fn clear_failures(&self, key: &str) {
        self.failures
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(key);
    }
}

fn rate_key(ext: Option<&Extension<ClientAddr>>) -> String {
    ext.map(|e| e.0 .0.ip().to_string())
        .unwrap_or_else(|| "unknown".into())
}

fn mint_verified_cookie(state: &WebState, origin: AuthOrigin) -> Response {
    let (sid, csrf) = state
        .auth
        .create_session_with_origin(Role::Operator, origin);
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let max_age = if origin == AuthOrigin::PendingWebAuthn2fa {
        120
    } else {
        SESSION_TTL_SECS
    };
    let same_site = if origin == AuthOrigin::PendingWebAuthn2fa {
        "Lax"
    } else {
        "Strict"
    };
    let cookie = format!(
        "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite={same_site}; Max-Age={max_age}{secure}"
    );
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({"ok": true, "role": "operator", "auth_origin": origin.as_str(), "csrf_token": csrf})),
    )
        .into_response()
}

pub async fn serve_lan_ca_pem(State(state): State<WebState>) -> Response {
    let (cert_path, _) = lan_ca_paths(&state.store_dir);
    match std::fs::read(&cert_path) {
        Ok(bytes) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/x-pem-file"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            bytes,
        )
            .into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "No LAN Root CA generated yet.").into_response(),
    }
}

pub async fn serve_spake2_js() -> impl IntoResponse {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        super::spake2p_js::SPAKE2P_JS,
    )
}

pub async fn auth_methods_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    let cfg = state.auth_config.snapshot();
    Json(json!({
        "password": cfg.spake2.is_some(),
        "passkey": !cfg.webauthn_creds.is_empty(),
        "oidc": cfg.oidc_configured(),
        "fido2_mode": cfg.fido2_mode.as_str(),
        "require_2fa": state.auth.has_pending_2fa(&headers),
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
pub struct SpakeStartReq {
    #[serde(default)]
    share_p: Option<String>,
}

pub async fn spake2_start_handler(
    State(state): State<WebState>,
    client_ext: Option<Extension<ClientAddr>>,
    headers: HeaderMap,
    Json(req): Json<SpakeStartReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    let rkey = rate_key(client_ext.as_ref());
    if state.auth_rt.is_rate_limited(&rkey) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Too many failed attempts. Try again later."})),
        )
            .into_response();
    }
    let Some(verifier) = state.auth_config.snapshot().spake2 else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Password login is not configured. Run 'backmux web password'."})),
        )
            .into_response();
    };
    // Step 1 (no share_p): return public salt and iteration count for PBKDF2.
    let Some(share_p) = req.share_p.filter(|s| !s.is_empty()) else {
        return Json(json!({
            "salt_hex": verifier.salt_hex,
            "pbkdf2_iters": verifier.pbkdf2_iters,
        }))
        .into_response();
    };
    // Step 2: compute server share Y, Z, V, and confirmation MAC cB.
    match spake2p::server_start(&verifier, &share_p) {
        Ok(ch) => {
            let cid = random_hex_32();
            let share_v = spake2p::hex(&ch.share_v);
            let server_mac = spake2p::hex(&ch.server_mac);
            let mut map = state
                .auth_rt
                .spake_challenges
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            map.retain(|_, v| v.expires_at > now);
            map.insert(
                cid.clone(),
                PendingSpake {
                    ch,
                    expires_at: now + SPAKE_CHAL_TTL,
                },
            );
            Json(json!({
                "challenge_id": cid,
                "share_v": share_v,
                "server_mac": server_mac,
            }))
            .into_response()
        }
        Err(e) => {
            state.auth_rt.record_failure(&rkey);
            (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct SpakeFinishReq {
    challenge_id: String,
    client_mac: String,
    aead_nonce: String,
    aead_ct: String,
}

pub async fn spake2_finish_handler(
    State(state): State<WebState>,
    client_ext: Option<Extension<ClientAddr>>,
    headers: HeaderMap,
    Json(req): Json<SpakeFinishReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    let rkey = rate_key(client_ext.as_ref());
    if state.auth_rt.is_rate_limited(&rkey) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Too many failed attempts. Try again later."})),
        )
            .into_response();
    }
    let pending = {
        let mut map = state
            .auth_rt
            .spake_challenges
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        map.remove(req.challenge_id.trim())
    };
    let Some(p) = pending else {
        state.auth_rt.record_failure(&rkey);
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Challenge expired or invalid."})),
        )
            .into_response();
    };
    match spake2p::server_finish(
        &p.ch,
        req.challenge_id.trim(),
        &req.client_mac,
        &req.aead_nonce,
        &req.aead_ct,
    ) {
        Ok(()) => {
            state.auth_rt.clear_failures(&rkey);
            mint_verified_cookie(&state, AuthOrigin::VerifiedOperator)
        }
        Err(e) => {
            state.auth_rt.record_failure(&rkey);
            (StatusCode::UNAUTHORIZED, Json(json!({"error": e}))).into_response()
        }
    }
}

#[derive(Deserialize, Default)]
pub struct OAuthStartQuery {
    #[serde(default)]
    return_to: Option<String>,
}

pub async fn oauth_start_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(q): Query<OAuthStartQuery>,
) -> Response {
    let cfg = state.auth_config.snapshot().oidc;
    if !cfg.enabled || cfg.issuer.is_empty() || cfg.client_id.is_empty() {
        return (StatusCode::NOT_FOUND, "OIDC sign-in is not configured.").into_response();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let scheme = if state.tls_active { "https" } else { "http" };
    let redirect_uri = format!("{scheme}://{host}/api/auth/oauth/callback");
    let client = match oauth_oidc::build_http_client(state.acme_ca_cert.as_deref()) {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let ep = match oauth_oidc::resolve_endpoints(&client, &cfg).await {
        Ok(e) => e,
        Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
    };
    let return_to = q.return_to.as_deref().unwrap_or("/");
    let (tx, auth_url) = oauth_oidc::create_tx_and_auth_url(&cfg, &ep, &redirect_uri, return_to);
    let sealed = match oauth_oidc::seal_tx_cookie(&state.auth_rt.oauth_cookie_key, &tx) {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let cookie = format!("{OAUTH_STATE_COOKIE}={sealed}; Path=/api/auth/oauth; HttpOnly; SameSite=Lax; Max-Age=300{secure}");
    let mut resp = Redirect::temporary(&auth_url).into_response();
    if let Ok(hv) = header::HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, hv);
    }
    resp
}

#[derive(Deserialize)]
pub struct OAuthCallbackQuery {
    code: String,
    state: String,
}

pub async fn oauth_callback_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Query(q): Query<OAuthCallbackQuery>,
) -> Response {
    let Some(raw_cookie) = extract_cookie(&headers, OAUTH_STATE_COOKIE) else {
        return (StatusCode::BAD_REQUEST, "Missing OAuth state cookie.").into_response();
    };
    let tx = match oauth_oidc::unseal_tx_cookie(&state.auth_rt.oauth_cookie_key, raw_cookie) {
        Ok(t) => t,
        Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
    };
    if !super::auth::ct_eq_bytes(q.state.as_bytes(), tx.state.as_bytes()) {
        return (StatusCode::FORBIDDEN, "OAuth state mismatch.").into_response();
    }
    let auth_cfg = state.auth_config.snapshot();
    let client = match oauth_oidc::build_http_client(state.acme_ca_cert.as_deref()) {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    };
    let ep = match oauth_oidc::resolve_endpoints(&client, &auth_cfg.oidc).await {
        Ok(e) => e,
        Err(e) => return (StatusCode::BAD_GATEWAY, e).into_response(),
    };
    if let Err(e) = oauth_oidc::exchange_and_verify(
        &client,
        &state.store_dir,
        &auth_cfg.oidc,
        &ep,
        &q.code,
        &tx,
    )
    .await
    {
        let code = if e.contains("allowlist") {
            StatusCode::FORBIDDEN
        } else {
            StatusCode::UNAUTHORIZED
        };
        return (code, e).into_response();
    }
    let need_2fa =
        auth_cfg.fido2_mode == Fido2Mode::RequiredWithOauth && !auth_cfg.webauthn_creds.is_empty();
    let origin = if need_2fa {
        AuthOrigin::PendingWebAuthn2fa
    } else {
        AuthOrigin::VerifiedOperator
    };
    let (sid, _) = state
        .auth
        .create_session_with_origin(Role::Operator, origin);
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let max_age = if need_2fa { 120 } else { SESSION_TTL_SECS };
    let dest = if need_2fa {
        format!(
            "{}{}2fa=1",
            tx.return_to,
            if tx.return_to.contains('?') { '&' } else { '?' }
        )
    } else {
        tx.return_to
    };
    let mut resp = Redirect::temporary(&dest).into_response();
    let clear_oauth = format!(
        "{OAUTH_STATE_COOKIE}=; Path=/api/auth/oauth; HttpOnly; SameSite=Lax; Max-Age=0{secure}"
    );
    let sess_cookie = format!(
        "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}"
    );
    if let Ok(hv) = header::HeaderValue::from_str(&clear_oauth) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    if let Ok(hv) = header::HeaderValue::from_str(&sess_cookie) {
        resp.headers_mut().append(header::SET_COOKIE, hv);
    }
    resp
}

#[derive(Deserialize, Default)]
pub struct WaRegStartReq {
    #[serde(default)]
    label: Option<String>,
}

pub async fn webauthn_reg_start_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: Option<Json<WaRegStartReq>>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    if let Err(msg) = state.auth.require_step_up(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let rp_id = extract_host_only(host).trim_matches(['[', ']']).to_string();
    let label = body
        .and_then(|b| b.label.clone())
        .unwrap_or_else(|| "Passkey".into());
    let challenge = state.auth_rt.webauthn.issue("create", rp_id.clone(), label);
    Json(json!({
        "challenge": challenge,
        "rp": { "id": rp_id, "name": "Backmux" },
        "user": { "id": "YmFja211eC1vcGVyYXRvcg", "name": "operator", "displayName": "Backmux Operator" },
        "pubKeyCredParams": [
            { "type": "public-key", "alg": -7 },
            { "type": "public-key", "alg": -257 }
        ],
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct WaRegFinishReq {
    challenge: String,
    client_data_json: String,
    attestation_object: String,
    #[serde(default)]
    label: Option<String>,
}

pub async fn webauthn_reg_finish_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<WaRegFinishReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    if let Err(msg) = state.auth.require_step_up(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    match webauthn::verify_registration(
        &state.auth_rt.webauthn,
        &req.challenge,
        &req.client_data_json,
        &req.attestation_object,
        req.label.as_deref(),
    ) {
        Ok(cred) => {
            let id = cred.id_b64url.clone();
            if let Err(e) = state.auth_config.update(|c| c.webauthn_creds.push(cred)) {
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e})))
                    .into_response();
            }
            Json(json!({"ok": true, "id": id})).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response(),
    }
}

pub async fn webauthn_login_start_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    let creds = state.auth_config.snapshot().webauthn_creds;
    if creds.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "No passkeys registered."})),
        )
            .into_response();
    }
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    let rp_id = extract_host_only(host).trim_matches(['[', ']']).to_string();
    let challenge = state
        .auth_rt
        .webauthn
        .issue("get", rp_id.clone(), String::new());
    let allow: Vec<_> = creds
        .iter()
        .map(|c| json!({"type": "public-key", "id": c.id_b64url}))
        .collect();
    Json(json!({"challenge": challenge, "rpId": rp_id, "allowCredentials": allow})).into_response()
}

#[derive(Deserialize)]
pub struct WaLoginFinishReq {
    challenge: String,
    credential_id: String,
    client_data_json: String,
    authenticator_data: String,
    signature: String,
}

pub async fn webauthn_login_finish_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<WaLoginFinishReq>,
) -> Response {
    if !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    let creds = state.auth_config.snapshot().webauthn_creds;
    match webauthn::verify_assertion(
        &state.auth_rt.webauthn,
        &creds,
        &req.challenge,
        &req.credential_id,
        &req.client_data_json,
        &req.authenticator_data,
        &req.signature,
    ) {
        Ok((cred_id, new_count)) => {
            let _ = state.auth_config.update(|c| {
                if let Some(slot) = c.webauthn_creds.iter_mut().find(|k| k.id_b64url == cred_id) {
                    slot.sign_count = new_count;
                }
            });
            mint_verified_cookie(&state, AuthOrigin::VerifiedOperator)
        }
        Err(e) => (StatusCode::UNAUTHORIZED, Json(json!({"error": e}))).into_response(),
    }
}

/// Silence unused import warning when `IpAddr` is only used on tests/future hooks.
#[allow(dead_code)]
fn _assert_ip_type(_: IpAddr) {}
