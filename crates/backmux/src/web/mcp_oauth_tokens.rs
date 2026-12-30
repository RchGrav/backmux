//! OAuth authorization-code exchange, refresh rotation and revocation.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

/// Exchange PKCE authorization codes or atomically rotate refresh tokens.
pub async fn token_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let params = parse_body_params(&headers, &body);
    let get = |key| params.get(key).map(String::as_str).unwrap_or("");
    let client_id = get("client_id");
    if !state
        .todo_mcp
        .oauth
        .authenticate_client(client_id, params.get("client_secret").map(String::as_str))
    {
        return oauth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "Valid registered client credentials are required.",
        );
    }
    let expected_resource = format!("{}/mcp/todo", request_origin(&state, &headers));
    if params
        .get("resource")
        .is_some_and(|resource| resource != &expected_resource)
    {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_target",
            "Resource must match this Todo MCP endpoint.",
        );
    }
    let payload = match get("grant_type") {
        "authorization_code" => {
            let code = get("code");
            let verifier = get("code_verifier");
            if code.is_empty()
                || !(43..=128).contains(&verifier.len())
                || !verifier
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
            {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "Missing code or valid PKCE code_verifier.",
                );
            }
            let now = unix_now();
            let entry = {
                let mut codes = state
                    .todo_mcp
                    .oauth
                    .codes
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                codes.retain(|_, c| c.expires_unix > now);
                codes.remove(code)
            };
            let Some(entry) = entry else {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    "Authorization code is invalid, expired, or already used.",
                );
            };
            if client_id != entry.client_id
                || get("redirect_uri") != entry.redirect_uri
                || expected_resource != entry.resource
            {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    "Client, redirect URI, or resource mismatch.",
                );
            }
            let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            if !ct_eq_str(&computed, &entry.code_challenge) {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_grant",
                    "PKCE S256 code_verifier check failed.",
                );
            }
            match state.todo_mcp.oauth.mint_grant_tokens(
                entry.client_id,
                entry.client_name,
                entry.scope,
                entry.resource,
                None,
            ) {
                Ok(value) => value,
                Err(_) => {
                    return oauth_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "server_error",
                        "Could not persist OAuth grant.",
                    )
                }
            }
        }
        "refresh_token" => {
            match state.todo_mcp.oauth.rotate_grant_tokens(
                get("refresh_token"),
                client_id,
                &expected_resource,
            ) {
                Ok(value) => value,
                Err(_) => {
                    return oauth_error(
                        StatusCode::BAD_REQUEST,
                        "invalid_grant",
                        "Refresh token unavailable for this client and resource.",
                    )
                }
            }
        }
        _ => {
            return oauth_error(
                StatusCode::BAD_REQUEST,
                "unsupported_grant_type",
                "Supported grant types: authorization_code, refresh_token.",
            )
        }
    };
    (
        StatusCode::OK,
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::PRAGMA, "no-cache"),
        ],
        Json(payload),
    )
        .into_response()
}

/// RFC 7009 client-authenticated revocation and live session eviction.
pub async fn revoke_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let params = parse_body_params(&headers, &body);
    let client_id = params.get("client_id").map(String::as_str).unwrap_or("");
    if !state
        .todo_mcp
        .oauth
        .authenticate_client(client_id, params.get("client_secret").map(String::as_str))
    {
        return oauth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_client",
            "Valid registered client credentials are required.",
        );
    }
    let Some(token) = params.get("token").filter(|token| !token.is_empty()) else {
        return oauth_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "Token is required.",
        );
    };
    match state.todo_mcp.oauth.revoke_token(token, client_id) {
        Ok(ids) => {
            for id in ids {
                state.todo_mcp.evict_grant_sessions(&id);
            }
        }
        Err(_) => {
            return oauth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "server_error",
                "Could not persist revocation.",
            )
        }
    }
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"ok": true})),
    )
        .into_response()
}
