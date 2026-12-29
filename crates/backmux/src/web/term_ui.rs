//! Default full-screen two-way interactive browser terminal page (`GET /`).
//!
//! Renders the one unified `crates/libth` player `<section data-th-recording ...>`
//! via `th::pinot::web_server::write_live_player_section` in both `PLAYER=1` and
//! `PLAYER=0` builds, wrapped in a thin Backmux auth/session/export host shell.

use super::api::WebState;
use super::auth::{
    can_auto_bootstrap_loopback, AuthOrigin, Role, SESSION_COOKIE, SESSION_TTL_SECS,
};
use super::proxy_proto::RequestProvenance;
use axum::extract::{Extension, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
#[path = "desktop_asset.rs"]
mod asset;

pub(super) async fn desktop_module() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        asset::JS,
    )
}

/// Serves the full-screen unified Pinot live terminal player (`GET /`).
/// Side-effect-free: never spawns a PTY during `GET`.
pub(super) async fn serve_terminal_index(
    State(state): State<WebState>,
    prov_ext: Option<Extension<RequestProvenance>>,
    headers: HeaderMap,
) -> Response {
    let prov = prov_ext.map(|e| e.0);
    if !state.is_allowed_listener_host_for(&headers, prov) {
        return (
            StatusCode::FORBIDDEN,
            "Invalid Host header on loopback listener.",
        )
            .into_response();
    }
    let mut set_cookie: Option<String> = None;
    if state.auth.session_details(&headers).is_none()
        && can_auto_bootstrap_loopback(
            prov.map_or(state.listener_is_loopback, |p| p.listener_is_loopback),
            prov.map_or(state.proxy_protocol, |p| p.proxy_enabled),
            prov.map(|p| p.peer_ip),
            prov.map(|p| p.client_ip),
            &headers,
        )
    {
        let (sid, _) = state
            .auth
            .create_session_with_origin(Role::Operator, AuthOrigin::LoopbackAuto);
        let secure = if state.secure_cookies && !prov.is_some_and(|p| p.listener_is_loopback) {
            "; Secure"
        } else {
            ""
        };
        set_cookie = Some(format!(
            "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}{secure}"
        ));
    }

    // Inert until the desktop opens a pane. Keep one copy of the shared
    // player in the response, regardless of the number of open views.
    let mut player_buf = Vec::new();
    if th::pinot::web_server::write_live_player_section(
        &mut player_buf,
        "",
        false,
        false,
        cfg!(feature = "player"),
    )
    .is_err()
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot load the terminal player",
        )
            .into_response();
    }
    let player = String::from_utf8_lossy(&player_buf);
    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="dark">
<title>Backmux Terminal</title>
<style>body{{background:#10141a;color:#d9e2eb;font:14px system-ui}}</style>
</head>
<body>
<main id="desktop"><p role="status">Opening Backmux…</p>
<a href="">Reload</a><noscript> Enable JavaScript to open the terminal.</noscript></main>
<template id="player">{player}</template>
<script src="/spake2.js"></script>
<script type="module" src="/desktop.js"></script>
</body>
</html>"#
    );
    let mut resp = (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN"),
        ],
        Html(html),
    )
        .into_response();
    if let Some(c) = set_cookie {
        if let Ok(hv) = header::HeaderValue::from_str(&c) {
            resp.headers_mut().append(header::SET_COOKIE, hv);
        }
    }
    resp
}
