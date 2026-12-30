//! Axum HTTP handlers for MCP OAuth 2.1 Dynamic Registration, PKCE Authorize/Token, and Revocation (#201).
use super::api::WebState;
use super::auth::{extract_bearer, AuthOrigin, Role};
use super::mcp_oauth::{
    append_query_params, ct_eq_str, html_escape, is_valid_redirect_uri, normalize_scopes,
    parse_body_params, random_hex, request_origin, sha256_hex, unix_now, PendingAuthCode,
    PendingConsentChallenge, RegisteredOAuthClient, CODE_TTL_SECS, CONSENT_TTL_SECS, MAX_CLIENTS,
    MAX_PENDING,
};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

fn oauth_error(status: StatusCode, code: &str, desc: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": code, "error_description": desc })),
    )
        .into_response()
}

#[derive(Deserialize, Default)]
pub struct RegisterClientReq {
    #[serde(default)]
    pub client_name: Option<String>,
    #[serde(default)]
    pub redirect_uris: Vec<String>,
    #[serde(default)]
    pub token_endpoint_auth_method: Option<String>,
}

/// `POST /oauth/register` (RFC 7591 Dynamic Client Registration).
pub async fn register_client_handler(
    State(state): State<WebState>,
    Json(req): Json<RegisterClientReq>,
) -> Response {
    if req.redirect_uris.is_empty()
        || !req
            .redirect_uris
            .iter()
            .all(|u| u.len() <= 4096 && is_valid_redirect_uri(u))
    {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_redirect_uri",
            "Provide at least one https:// or loopback http:// redirect_uri without fragments.",
        );
    }
    let auth_method = req.token_endpoint_auth_method.as_deref().unwrap_or("none");
    if !matches!(auth_method, "none" | "client_secret_post") {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_client_metadata",
            "Unsupported token_endpoint_auth_method.",
        );
    }
    let client_id = format!("mcp_client_{}", random_hex(12));
    let client_name: String = req
        .client_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("MCP Client")
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect();
    let raw_secret =
        (auth_method == "client_secret_post").then(|| format!("bmtodo_cs_{}", random_hex(24)));
    let now = unix_now();
    let entry = RegisteredOAuthClient {
        client_id: client_id.clone(),
        client_name: client_name.clone(),
        redirect_uris: req.redirect_uris.clone(),
        client_secret_sha256: raw_secret.as_deref().map(sha256_hex),
        created_unix: now,
    };
    {
        let oauth = &state.todo_mcp.oauth;
        let mut guard = oauth.persisted.lock().unwrap_or_else(|p| p.into_inner());
        if guard.clients.len() >= MAX_CLIENTS {
            return oauth_error(
                StatusCode::TOO_MANY_REQUESTS,
                "temporarily_unavailable",
                "OAuth client registration limit reached.",
            );
        }
        guard.clients.insert(client_id.clone(), entry);
        if oauth.save_locked(&guard).is_err() {
            guard.clients.remove(&client_id);
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Could not persist OAuth client.",
            );
        }
    }
    let mut out = json!({
        "client_id": client_id,
        "client_name": client_name,
        "redirect_uris": req.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": if raw_secret.is_some() { "client_secret_post" } else { "none" },
        "client_id_issued_at": now,
    });
    if let Some(sec) = raw_secret {
        out["client_secret"] = Value::String(sec);
        out["client_secret_expires_at"] = json!(0);
    }
    (
        StatusCode::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(out),
    )
        .into_response()
}

/// `GET /oauth/authorize` — validate PKCE request and render operator consent page.
pub async fn authorize_get_handler(
    State(state): State<WebState>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if q.get("response_type").map(String::as_str) != Some("code") {
        return (
            StatusCode::BAD_REQUEST,
            "unsupported_response_type: expected response_type=code",
        )
            .into_response();
    }
    let client_id = q.get("client_id").map(String::as_str).unwrap_or("");
    let redirect_uri = q.get("redirect_uri").map(String::as_str).unwrap_or("");
    let client_name = match state
        .todo_mcp
        .oauth
        .validate_client_redirect(client_id, redirect_uri)
    {
        Ok(n) => n,
        Err(msg) => return (StatusCode::BAD_REQUEST, msg).into_response(),
    };
    let challenge = q
        .get("code_challenge")
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let method = q
        .get("code_challenge_method")
        .map(String::as_str)
        .unwrap_or("");
    if challenge.len() != 43
        || !challenge
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        || method != "S256"
    {
        return (
            StatusCode::BAD_REQUEST,
            "invalid_request: OAuth 2.1 S256 PKCE code_challenge and code_challenge_method=S256 are required",
        )
            .into_response();
    }
    let origin = request_origin(&state, &headers);
    let default_res = format!("{origin}/mcp/todo");
    let resource = q
        .get("resource")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_res)
        .to_string();
    if resource != default_res {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_target",
            "Resource must match this Todo MCP endpoint.",
        );
    }
    let scope = match normalize_scopes(q.get("scope").map(String::as_str)) {
        Ok(scope) => scope,
        Err(msg) => return oauth_error(StatusCode::BAD_REQUEST, "invalid_scope", msg),
    };
    let oauth_state = q.get("state").cloned().unwrap_or_default();

    let consent_id = random_hex(16);
    let now = unix_now();
    {
        let mut map = state
            .todo_mcp
            .oauth
            .consents
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.retain(|_, v| v.expires_unix > now);
        if map.len() >= MAX_PENDING {
            return oauth_error(
                StatusCode::TOO_MANY_REQUESTS,
                "temporarily_unavailable",
                "Too many pending authorization requests.",
            );
        }
        map.insert(
            consent_id.clone(),
            PendingConsentChallenge {
                client_id: client_id.to_string(),
                client_name: client_name.clone(),
                redirect_uri: redirect_uri.to_string(),
                code_challenge: challenge.to_string(),
                scope: scope.clone(),
                state: oauth_state,
                resource,
                expires_unix: now + CONSENT_TTL_SECS,
            },
        );
    }

    let verified_session = state
        .auth
        .session_details(&headers)
        .filter(|(r, orig, _)| *r == Role::Operator && *orig == AuthOrigin::VerifiedOperator);
    let token_input_html = if let Some((_, _, csrf)) = verified_session {
        format!(
            "<input type=\"hidden\" name=\"csrf_token\" value=\"{}\" /><p>Signed in as verified Backmux Operator.</p>",
            html_escape(&csrf)
        )
    } else {
        "<label>Operator Access Token:<br/><input type=\"password\" name=\"operator_token\" required style=\"width:100%;padding:8px;margin-top:4px\" /></label><p style=\"font-size:12px;opacity:.8\">Or sign in at <a href=\"/board\" target=\"_blank\">/board</a> first.</p>".to_string()
    };

    let page = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Authorize Backmux Todo MCP</title></head>\
         <body style=\"font-family:system-ui,sans-serif;background:#11161c;color:#e6edf3;display:flex;justify-content:center;padding:48px 16px\">\
         <form method=\"POST\" action=\"/oauth/authorize\" style=\"max-width:460px;width:100%;background:#18202a;border:1px solid #2d3a4b;border-radius:10px;padding:24px\">\
         <h2 style=\"margin-top:0\">Authorize Todo MCP Access</h2>\
         <p><strong>{}</strong> requests scoped access to <strong>Backmux Todo</strong> (project: <code>{}</code>).</p>\
         <p style=\"font-size:13px;background:#0d1218;padding:10px;border-radius:6px\">Scopes: <code>{}</code><br/>Endpoint: <code>/mcp/todo</code> (terminal &amp; process broker excluded)</p>\
         <input type=\"hidden\" name=\"consent_id\" value=\"{}\" />{}\
         <div style=\"display:flex;gap:12px;margin-top:18px\">\
         <button type=\"submit\" name=\"decision\" value=\"approve\" style=\"flex:1;padding:10px;background:#238636;color:#fff;border:0;border-radius:6px;cursor:pointer\">Approve</button>\
         <button type=\"submit\" name=\"decision\" value=\"deny\" style=\"padding:10px 16px;background:#30363d;color:#e6edf3;border:0;border-radius:6px;cursor:pointer\">Deny</button>\
         </div></form></body></html>",
        html_escape(&client_name),
        html_escape(&state.project_name),
        html_escape(&scope),
        html_escape(&consent_id),
        token_input_html,
    );
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        Html(page),
    )
        .into_response()
}

/// `POST /oauth/authorize` — verify operator approval and redirect with single-use PKCE `code`.
pub async fn authorize_post_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let params = parse_body_params(&headers, &body);
    let now = unix_now();
    let pending = if let Some(cid) = params.get("consent_id").filter(|s| !s.is_empty()) {
        let mut map = state
            .todo_mcp
            .oauth
            .consents
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        map.retain(|_, v| v.expires_unix > now);
        let Some(p) = map.remove(cid) else {
            return (
                StatusCode::BAD_REQUEST,
                "Consent request expired; retry authorization.",
            )
                .into_response();
        };
        p
    } else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "A pending consent_id is required.",
        );
    };

    if params.get("decision").map(String::as_str) == Some("deny") {
        let loc = append_query_params(
            &pending.redirect_uri,
            &[("error", "access_denied"), ("state", &pending.state)],
        );
        return Redirect::to(&loc).into_response();
    }

    if params.get("decision").map(String::as_str) != Some("approve") {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Explicit approval is required.",
        );
    }
    let bearer_ok = extract_bearer(&headers)
        .and_then(|t| state.auth.verify_token(t))
        .is_some_and(|r| r == Role::Operator);
    let form_tok_ok = params
        .get("operator_token")
        .and_then(|t| state.auth.verify_token(t))
        .is_some_and(|r| r == Role::Operator);
    let session_ok = state
        .auth
        .session_details(&headers)
        .is_some_and(|(r, orig, csrf)| {
            r == Role::Operator
                && orig == AuthOrigin::VerifiedOperator
                && !csrf.is_empty()
                && params
                    .get("csrf_token")
                    .is_some_and(|c| ct_eq_str(c, &csrf))
        });

    if !(bearer_ok || form_tok_ok || session_ok) {
        return (
            StatusCode::UNAUTHORIZED,
            "Operator verification required to approve OAuth grant.",
        )
            .into_response();
    }

    let code = format!("bmtodo_code_{}", random_hex(24));
    {
        let mut codes = state
            .todo_mcp
            .oauth
            .codes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        codes.retain(|_, c| c.expires_unix > now);
        if codes.len() >= MAX_PENDING {
            return oauth_error(
                StatusCode::TOO_MANY_REQUESTS,
                "temporarily_unavailable",
                "Too many pending authorization codes.",
            );
        }
        codes.insert(
            code.clone(),
            PendingAuthCode {
                client_id: pending.client_id,
                client_name: pending.client_name,
                redirect_uri: pending.redirect_uri.clone(),
                code_challenge: pending.code_challenge,
                scope: pending.scope,
                resource: pending.resource,
                expires_unix: now + CODE_TTL_SECS,
            },
        );
    }
    let loc = append_query_params(
        &pending.redirect_uri,
        &[("code", &code), ("state", &pending.state)],
    );
    Redirect::to(&loc).into_response()
}

#[path = "mcp_oauth_tokens.rs"]
mod tokens;
pub use tokens::{revoke_handler, token_handler};
