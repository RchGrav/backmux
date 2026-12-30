//! HTTP handlers for `GET /pair` and `/api/pair/*` (`#198` / `A3`).
//!
//! Cryptographically channel-binds the 7-word `SPAKE2+` proof to the active TLS
//! connection's leaf `SubjectPublicKeyInfo` (`TlsServerSpki`) so first-contact
//! LAN pairing defeats active MITM interception while keeping the 7-word phrase
//! strictly out of URLs, query strings, logs, and disk files.
use super::api::WebState;
use super::auth::{
    check_same_origin, random_hex_32, unix_now, Role, SESSION_COOKIE, SESSION_TTL_SECS,
};
use super::discovery::default_friendly_name;
use super::lan_ca::{ca_fingerprint_sha256, lan_ca_paths};
use super::pairing::{
    list_paired_devices, load_invite, record_paired_device, revoke_paired_device, save_invite,
    verify_reconnect_credential,
};
use super::proxy_proto::ClientAddr;
use super::server_loops::TlsServerSpki;
use super::spake2p::{self, ServerChallenge};
use super::state::WebConfigFile;
use axum::extract::{Extension, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PAIR_CHAL_TTL: Duration = Duration::from_secs(60);

struct PendingPairChallenge {
    pairing_id: String,
    ch: ServerChallenge,
    expected_spki_hex: String,
    expires_at: Instant,
}

#[derive(Default)]
pub struct PairingRuntime {
    challenges: Mutex<HashMap<String, PendingPairChallenge>>,
    invite_lock: Mutex<()>,
}

fn spki_hex(ext: Option<&Extension<TlsServerSpki>>) -> String {
    ext.map(|e| e.0.hex())
        .unwrap_or_else(|| "plain-http".into())
}

fn rate_key(ext: Option<&Extension<ClientAddr>>) -> String {
    ext.map(|e| format!("pair:{}", e.0 .0.ip()))
        .unwrap_or_else(|| "pair:unknown".into())
}

/// `GET /pair` — Direct trusted-HTTPS browser pairing page (never puts phrase in URLs).
pub async fn serve_pair_page(State(state): State<WebState>) -> Response {
    let cfg = WebConfigFile::load(&state.store_dir);
    let friendly = cfg
        .advertise_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_friendly_name);
    let html = PAIR_HTML.replace("__SERVER_NAME__", &html_escape(&friendly));
    (
        [
            (header::CACHE_CONTROL, "no-store"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        Html(html),
    )
        .into_response()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `GET /api/pair/info` — Public pairing readiness & TLS SPKI metadata.
pub async fn pair_info_handler(
    State(state): State<WebState>,
    spki_ext: Option<Extension<TlsServerSpki>>,
) -> Response {
    let cfg = WebConfigFile::load(&state.store_dir);
    let friendly = cfg
        .advertise_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_friendly_name);
    let now = unix_now();
    let inv = load_invite(&state.store_dir);
    let open = inv.as_ref().is_some_and(|i| i.is_open(now));
    Json(json!({
        "ok": true,
        "friendly_name": friendly,
        "pairing_open": open,
        "pairing_id": inv.as_ref().filter(|_| open).map(|i| i.pairing_id.clone()),
        "expires_unix": inv.as_ref().filter(|_| open).map(|i| i.expires_unix),
        "tls_spki_sha256": spki_hex(spki_ext.as_ref()),
        "lan_ca_sha256": ca_fingerprint_sha256(&state.store_dir),
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
pub struct PairStartReq {
    #[serde(default)]
    share_p: Option<String>,
}

/// `POST /api/pair/spake2/start` — Step 1 (fetch PBKDF2 salt) and Step 2 (issue server share `pB`).
pub async fn pair_spake2_start_handler(
    State(state): State<WebState>,
    client_ext: Option<Extension<ClientAddr>>,
    spki_ext: Option<Extension<TlsServerSpki>>,
    headers: HeaderMap,
    Json(req): Json<PairStartReq>,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin pairing rejected."})),
        )
            .into_response();
    }
    let rkey = rate_key(client_ext.as_ref());
    if state.auth_rt.is_rate_limited_for(&rkey) {
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": "Too many failed pairing attempts. Wait 60s or mint a new phrase."}))).into_response();
    }
    let Some(inv) = load_invite(&state.store_dir) else {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "No active pairing invitation. Choose Local network -> Pair device on the server."}))).into_response();
    };
    if inv.consumed {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Pairing invitation was already used. Generate a new 7-word phrase on the server."}))).into_response();
    }
    if unix_now() >= inv.expires_unix {
        return (StatusCode::GONE, Json(json!({"error": "Pairing invitation expired. Generate a new 7-word phrase on the server."}))).into_response();
    }
    if inv.attempts_left == 0 {
        return (StatusCode::TOO_MANY_REQUESTS, Json(json!({"error": "Pairing invitation locked after failed attempts. Generate a new 7-word phrase."}))).into_response();
    }
    let tls_spki = spki_hex(spki_ext.as_ref());
    let Some(share_p) = req.share_p.filter(|s| !s.is_empty()) else {
        return Json(json!({
            "pairing_id": inv.pairing_id,
            "salt_hex": inv.verifier.salt_hex,
            "pbkdf2_iters": inv.verifier.pbkdf2_iters,
            "tls_spki_sha256": tls_spki,
        }))
        .into_response();
    };
    match spake2p::server_start(&inv.verifier, &share_p) {
        Ok(ch) => {
            let cid = random_hex_32();
            let share_v = spake2p::hex(&ch.share_v);
            let server_mac = spake2p::hex(&ch.server_mac);
            let mut map = state
                .pair_rt
                .challenges
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            map.retain(|_, v| v.expires_at > now);
            // Bound pending work independently of how many clients discover the server.
            if map.len() >= 64 {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({"error": "Pairing is busy. Retry shortly."})),
                )
                    .into_response();
            }
            map.insert(
                cid.clone(),
                PendingPairChallenge {
                    pairing_id: inv.pairing_id.clone(),
                    ch,
                    expected_spki_hex: tls_spki.clone(),
                    expires_at: now + PAIR_CHAL_TTL,
                },
            );
            Json(json!({
                "challenge_id": cid,
                "pairing_id": inv.pairing_id,
                "share_v": share_v,
                "server_mac": server_mac,
                "tls_spki_sha256": tls_spki,
            }))
            .into_response()
        }
        Err(e) => {
            state.auth_rt.record_failure_for(&rkey);
            (StatusCode::BAD_REQUEST, Json(json!({"error": e}))).into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct PairFinishReq {
    challenge_id: String,
    client_mac: String,
    aead_nonce: String,
    aead_ct: String,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    route_used: Option<String>,
}

/// `POST /api/pair/spake2/finish` — Verify channel-bound `SPAKE2+` proof, burn single-use
/// invitation, register paired device, and issue session cookie + reconnect credential.
pub async fn pair_spake2_finish_handler(
    State(state): State<WebState>,
    client_ext: Option<Extension<ClientAddr>>,
    spki_ext: Option<Extension<TlsServerSpki>>,
    headers: HeaderMap,
    Json(req): Json<PairFinishReq>,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin pairing rejected."})),
        )
            .into_response();
    }
    let rkey = rate_key(client_ext.as_ref());
    if state.auth_rt.is_rate_limited_for(&rkey) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(json!({"error": "Too many failed pairing attempts."})),
        )
            .into_response();
    }
    let pending = {
        let mut map = state
            .pair_rt
            .challenges
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        map.remove(req.challenge_id.trim())
    };
    let Some(p) = pending else {
        state.auth_rt.record_failure_for(&rkey);
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Pairing challenge expired or invalid."})),
        )
            .into_response();
    };
    let live_spki = spki_hex(spki_ext.as_ref());
    if live_spki != p.expected_spki_hex {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "TLS SPKI changed mid-handshake."})),
        )
            .into_response();
    }
    let device_name = req
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Browser device");
    let route_used = match req.route_used.as_deref() {
        Some("desktop-helper-loopback") => "desktop-helper-loopback",
        _ => "direct-https-browser",
    };
    let bound_msg = format!(
        "pair:{}:{}:{}:{}",
        req.challenge_id.trim(),
        p.expected_spki_hex,
        route_used,
        device_name
    );

    let _guard = state
        .pair_rt
        .invite_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(mut inv) = load_invite(&state.store_dir) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error": "Pairing invitation no longer exists."})),
        )
            .into_response();
    };
    if inv.pairing_id != p.pairing_id || inv.consumed {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Pairing invitation was already used. Generate a new 7-word phrase."}))).into_response();
    }
    if unix_now() >= inv.expires_unix || inv.attempts_left == 0 {
        return (
            StatusCode::GONE,
            Json(json!({"error": "Pairing invitation expired or locked."})),
        )
            .into_response();
    }

    if let Err(_e) = spake2p::server_finish(
        &p.ch,
        &bound_msg,
        &req.client_mac,
        &req.aead_nonce,
        &req.aead_ct,
    ) {
        inv.attempts_left = inv.attempts_left.saturating_sub(1);
        let _ = save_invite(&state.store_dir, &inv);
        state.auth_rt.record_failure_for(&rkey);
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({
                "error": format!("Incorrect 7-word pairing phrase ({} attempts remaining).", inv.attempts_left),
                "attempts_left": inv.attempts_left,
            })),
        )
            .into_response();
    }

    state.auth_rt.clear_failures_for(&rkey);
    let (dev, reconnect_secret) =
        match record_paired_device(&state.store_dir, device_name, route_used) {
            Ok(pair) => pair,
            Err(e) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e})))
                    .into_response()
            }
        };
    inv.consumed = true;
    inv.consumed_by_device = Some(dev.device_id.clone());
    if let Err(e) = save_invite(&state.store_dir, &inv) {
        let _ = revoke_paired_device(&state.store_dir, None, &dev.device_id);
        return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response();
    }

    let (sid, csrf) = state
        .auth
        .create_paired_device_session(Role::Operator, &dev.device_id);
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let cookie = format!(
        "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}{secure}"
    );
    let (ca_path, _) = lan_ca_paths(&state.store_dir);
    let lan_ca_pem = std::fs::read_to_string(ca_path).ok();
    let confirmed_payload = json!({
        "binding": bound_msg,
        "friendly_name": WebConfigFile::load(&state.store_dir).advertise_name
            .filter(|name| !name.trim().is_empty()).unwrap_or_else(default_friendly_name),
        "device_id": dev.device_id,
        "device_name": dev.device_name,
        "route_used": dev.route_used,
        "reconnect_secret": *reconnect_secret,
        "lan_ca_pem": lan_ca_pem,
    })
    .to_string();
    let confirmation = spake2p::confirm_pairing_result(&p.ch, &confirmed_payload);

    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({
            "ok": true,
            "device_id": dev.device_id,
            "device_name": dev.device_name,
            "route_used": dev.route_used,
            "reconnect_secret": *reconnect_secret,
            "csrf_token": csrf,
            "lan_ca_pem": lan_ca_pem,
            "confirmed_payload": confirmed_payload,
            "confirmation": confirmation,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct ReconnectReq {
    device_id: String,
    reconnect_secret: String,
}

/// `POST /api/pair/reconnect` — Exchange remembered device credential for a fresh cookie.
pub async fn pair_reconnect_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<ReconnectReq>,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin reconnect rejected."})),
        )
            .into_response();
    }
    let Some(dev) = verify_reconnect_credential(
        &state.store_dir,
        req.device_id.trim(),
        req.reconnect_secret.trim(),
    ) else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Paired device credential was revoked or is invalid."})),
        )
            .into_response();
    };
    let (sid, csrf) = state
        .auth
        .create_paired_device_session(Role::Operator, &dev.device_id);
    let secure = if state.secure_cookies { "; Secure" } else { "" };
    let cookie = format!(
        "{SESSION_COOKIE}={sid}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_TTL_SECS}{secure}"
    );
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({
            "ok": true,
            "device_id": dev.device_id,
            "device_name": dev.device_name,
            "route_used": dev.route_used,
            "csrf_token": csrf,
        })),
    )
        .into_response()
}

/// `GET /api/pair/devices` — Operator list of paired devices (no secrets).
pub async fn pair_devices_handler(State(state): State<WebState>, headers: HeaderMap) -> Response {
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Operator authentication required."})),
        )
            .into_response();
    }
    let devices: Vec<_> = list_paired_devices(&state.store_dir)
        .into_iter()
        .map(|d| {
            json!({
                "device_id": d.device_id,
                "device_name": d.device_name,
                "route_used": d.route_used,
                "paired_unix": d.paired_unix,
                "last_seen_unix": d.last_seen_unix,
                "revoked": d.revoked,
            })
        })
        .collect();
    Json(json!({"ok": true, "devices": devices})).into_response()
}

#[derive(Deserialize)]
pub struct RevokeReq {
    device_id: String,
}

/// `POST /api/pair/revoke` — Revoke a paired device immediately.
pub async fn pair_revoke_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
    Json(req): Json<RevokeReq>,
) -> Response {
    if headers.contains_key(header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin rejected."})),
        )
            .into_response();
    }
    if state.auth.session_role(&headers) != Some(Role::Operator) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Operator authentication required."})),
        )
            .into_response();
    }
    if let Err(msg) = state.auth.verify_mutation_csrf(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": msg}))).into_response();
    }
    match revoke_paired_device(&state.store_dir, Some(&state.auth), req.device_id.trim()) {
        Ok(revoked) => Json(json!({"ok": true, "revoked": revoked})).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e}))).into_response(),
    }
}

const PAIR_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="dark">
<title>Pair Device — Backmux</title>
<style>
body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0f141b;color:#e4ebf2;font:14px/1.45 system-ui,sans-serif}
.card{width:min(440px,92vw);background:#171f2a;border:1px solid #2b384b;border-radius:10px;padding:24px;box-sizing:border-box}
h1{margin:0 0 6px;font-size:19px}
.sub{color:#9aa9bc;margin:0 0 18px;font-size:13px}
label{display:block;font-size:12px;color:#b5c3d3;margin:12px 0 4px}
input{width:100%;box-sizing:border-box;background:#0f141b;color:#e4ebf2;border:1px solid #35465e;border-radius:6px;padding:10px;font:14px monospace}
button{margin-top:16px;width:100%;background:#2d7ff9;color:#fff;border:0;border-radius:6px;padding:10px 14px;font:600 14px system-ui;cursor:pointer}
button.sec{background:#243142;margin-top:8px}
#msg{margin-top:12px;font-size:13px;color:#ff8b8b;min-height:18px}
</style>
</head>
<body>
<main class="card">
<h1>Pair with __SERVER_NAME__</h1>
<p class="sub">Enter the 7-word one-time phrase shown in Backmux Server &rarr; Local network &rarr; Pair device. The phrase is verified via SPAKE2+ and never sent over the network.</p>
<form id="f" autocomplete="off">
<label for="dev">This device name</label>
<input id="dev" name="dev" value="Browser" maxlength="48" required>
<label for="pw">7-word pairing phrase</label>
<input id="pw" name="pw" placeholder="word1 word2 word3 word4 word5 word6 word7" required autofocus>
<button type="submit" id="btn">Pair device</button>
</form>
<button type="button" id="rec" class="sec" hidden>Reconnect remembered device</button>
<div id="msg" role="alert"></div>
</main>
<script src="/spake2.js"></script>
<script>
(function(){
  const saved = (() => { try { return JSON.parse(localStorage.getItem("bm_paired_device")||"null"); } catch(_){ return null; } })();
  const recBtn = document.getElementById("rec"), msg = document.getElementById("msg");
  if (saved && saved.device_id && saved.reconnect_secret) {
    recBtn.hidden = false;
    recBtn.textContent = "Reconnect as " + (saved.device_name || saved.device_id);
    recBtn.onclick = async () => {
      msg.textContent = "";
      const r = await fetch("/api/pair/reconnect", {method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify(saved)});
      const j = await r.json().catch(()=>({}));
      if (!r.ok) { msg.textContent = j.error || "Reconnect failed."; return; }
      location.replace("/");
    };
  }
  document.getElementById("f").onsubmit = async (ev) => {
    ev.preventDefault();
    msg.textContent = "";
    const phrase = document.getElementById("pw").value.trim().toLowerCase().split(/[\s-]+/).filter(Boolean).join(" ");
    const dev = document.getElementById("dev").value.trim() || "Browser";
    if (phrase.split(" ").length !== 7) { msg.textContent = "Enter all 7 words."; return; }
    try {
      const s0 = await fetch("/api/pair/spake2/start", {method:"POST",headers:{"Content-Type":"application/json"},body:"{}"});
      const j0 = await s0.json().catch(()=>({}));
      if (!s0.ok) throw new Error(j0.error || "Pairing unavailable.");
      const st = window.bmSpake2Client.start(phrase, j0.salt_hex, j0.pbkdf2_iters);
      const s1 = await fetch("/api/pair/spake2/start", {method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({share_p:st.share_p})});
      const j1 = await s1.json().catch(()=>({}));
      if (!s1.ok) throw new Error(j1.error || "Pairing challenge failed.");
      const bound = "pair:" + j1.challenge_id + ":" + j1.tls_spki_sha256 + ":direct-https-browser:" + dev;
      const proof = window.bmSpake2Client.finish(st.w0, st.w1, st.x, st.share_p, j1.share_v, j1.server_mac, bound);
      const s2 = await fetch("/api/pair/spake2/finish", {method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({challenge_id:j1.challenge_id,device_name:dev,route_used:"direct-https-browser",...proof})});
      const j2 = await s2.json().catch(()=>({}));
      if (!s2.ok) throw new Error(j2.error || "Incorrect 7-word pairing phrase.");
      try { localStorage.setItem("bm_paired_device", JSON.stringify({device_id:j2.device_id,device_name:j2.device_name,reconnect_secret:j2.reconnect_secret})); } catch(_){}
      location.replace("/");
    } catch (e) { msg.textContent = e.message || String(e); }
  };
})();
</script>
</body>
</html>"#;
