//! Authenticated management endpoints and event-driven service lifecycle helpers
//! shared by `web.status`, `web.control`, `web.open`, and the TUI Server panel.
use super::api::WebState;
use super::auth::{check_same_origin, Role};
use super::browser::open_browser_url;
pub use super::manage_tx::apply_config_transaction;
pub use super::service::{restart_service, start_service, stop_service};
use super::state::{read_live_status, WebConfigFile, WebMode, WebStatusFile};
use crate::http_client::{post_json, RequestOpts};
use crate::project::Project;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn bearer_or_session_role(state: &WebState, headers: &HeaderMap) -> Option<Role> {
    state.auth.session_role(headers)
}

/// `POST /api/auth/mint-code` — mint a single-use 60s fragment exchange code.
/// Requires operator authentication (Bearer token or operator session cookie).
pub(super) async fn mint_code_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if headers.contains_key(axum::http::header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": "Cross-origin request rejected."})),
        )
            .into_response();
    }
    if bearer_or_session_role(&state, &headers) != Some(Role::Operator) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Operator authentication required."})),
        )
            .into_response();
    }
    if let Err(msg) = state.auth.require_step_up(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": msg})),
        )
            .into_response();
    }
    let code = state.auth.create_exchange_code(Role::Operator);
    (StatusCode::OK, Json(json!({"ok": true, "code": code}))).into_response()
}

/// `POST /api/acme/renew` — wake ACME IP/FQDN renewal loops immediately via `Notify`.
pub(super) async fn acme_renew_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if headers.contains_key(axum::http::header::ORIGIN) && !check_same_origin(&headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"ok": false, "error": "Cross-origin request rejected."})),
        )
            .into_response();
    }
    if bearer_or_session_role(&state, &headers) != Some(Role::Operator) {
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
    state.acme_renew.notify_waiters();
    (StatusCode::OK, Json(json!({"ok": true, "triggered": true}))).into_response()
}

/// `GET /api/web/status` — sanitized live listener and certificate/ARI status.
pub(super) async fn web_status_handler(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    if bearer_or_session_role(&state, &headers).is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"ok": false, "error": "Sign in required."})),
        )
            .into_response();
    }
    (StatusCode::OK, Json(state.status.snapshot())).into_response()
}

fn format_bound_url(scheme: &str, raw: &str) -> Option<String> {
    let sa = raw.parse::<std::net::SocketAddr>().ok()?;
    let host = if sa.ip().is_unspecified() {
        if sa.is_ipv6() {
            "[::1]".into()
        } else {
            "127.0.0.1".into()
        }
    } else if sa.is_ipv6() {
        format!("[{}]", sa.ip())
    } else {
        sa.ip().to_string()
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    if sa.port() == default_port {
        Some(format!("{scheme}://{host}"))
    } else {
        Some(format!("{scheme}://{host}:{}", sa.port()))
    }
}

/// Derive a clean local open URL strictly from the active bound listener (`#84`).
/// Never falls back to saved config or hardcoded `http://127.0.0.1:8787`.
pub fn active_bound_open_url(status: &WebStatusFile) -> Result<String, String> {
    if !status.running {
        return Err("backmux web is not running.".into());
    }
    for (scheme, candidate) in [
        ("http", status.local_http_addr.as_deref()),
        ("https", status.https_addr.as_deref()),
        ("http", status.http_addr.as_deref().filter(|_| !status.tls)),
    ] {
        if let Some(url) = candidate.and_then(|raw| format_bound_url(scheme, raw)) {
            return Ok(url);
        }
    }
    if status.proxy_http_addr.is_some() || status.proxy_https_addr.is_some() {
        return Err("Only a proxy listener is active. Open the upstream reverse proxy URL or enable a Local listener.".into());
    }
    Err("Active web server did not publish a bound listener address.".into())
}

/// Compute a clean local base URL (never containing tokens or fragments).
pub fn local_base_url(status: &WebStatusFile, cfg: &WebConfigFile) -> String {
    if status.running {
        if let Ok(bound_url) = active_bound_open_url(status) {
            return bound_url;
        }
    }
    if let Some(url) = status.local_url.as_deref().filter(|s| !s.is_empty()) {
        return url.trim_end_matches('/').to_string();
    }
    if status.tls || (!status.running && cfg.is_local_enabled() && cfg.lan_addr.is_some()) {
        let configured = cfg.lan_addr.map(|a| a.to_string());
        let addr = status
            .https_addr
            .as_deref()
            .or(configured.as_deref())
            .unwrap_or(cfg.https_addr.as_str());
        let host = if let Ok(sa) = addr.parse::<std::net::SocketAddr>() {
            let ip = if sa.ip().is_unspecified() {
                if sa.is_ipv6() {
                    "[::1]".into()
                } else {
                    "127.0.0.1".into()
                }
            } else if sa.is_ipv6() {
                format!("[{}]", sa.ip())
            } else {
                sa.ip().to_string()
            };
            if sa.port() == 443 {
                ip
            } else {
                format!("{ip}:{}", sa.port())
            }
        } else {
            addr.to_string()
        };
        format!("https://{host}")
    } else {
        let addr = status
            .http_addr
            .as_deref()
            .unwrap_or(cfg.http_only_addr.as_str());
        let host = if let Ok(sa) = addr.parse::<std::net::SocketAddr>() {
            let ip = if sa.ip().is_unspecified() {
                if sa.is_ipv6() {
                    "[::1]".into()
                } else {
                    "127.0.0.1".into()
                }
            } else if sa.is_ipv6() {
                format!("[{}]", sa.ip())
            } else {
                sa.ip().to_string()
            };
            if sa.port() == 80 {
                ip
            } else {
                format!("{ip}:{}", sa.port())
            }
        } else {
            addr.to_string()
        };
        format!("http://{host}")
    }
}

pub fn read_operator_token_path(store_dir: &Path) -> PathBuf {
    store_dir.join("web").join("operator.token")
}

fn read_operator_token_internal(store_dir: &Path) -> Result<String, String> {
    let path = read_operator_token_path(store_dir);
    let raw = std::fs::read_to_string(&path)
        .map_err(|_| format!("Cannot read operator token file at {}.", path.display()))?;
    let token = raw.trim().to_string();
    if token.is_empty() {
        return Err("Operator token file is empty.".into());
    }
    Ok(token)
}

fn management_options(store_dir: &Path, status: &WebStatusFile) -> Result<RequestOpts, String> {
    let root_ca_pem = if status.uses_lan_ca {
        let (cert, _) = super::lan_ca::lan_ca_paths(store_dir);
        Some(std::fs::read(&cert).map_err(|e| format!("Cannot read {}: {e}", cert.display()))?)
    } else {
        None
    };
    Ok(RequestOpts {
        timeout: Duration::from_secs(5),
        max_bytes: 16 * 1024,
        no_proxy: true,
        accept_invalid_loopback_tls: root_ca_pem.is_none(),
        root_ca_pem,
    })
}

/// Trigger immediate ACME renewal on the running `backmux web` server.
pub fn trigger_renew(store_dir: &Path) -> Result<Value, String> {
    let st = read_live_status(store_dir);
    if !st.running {
        return Err("backmux web is not running.".into());
    }
    let base = active_bound_open_url(&st)?;
    let token = read_operator_token_internal(store_dir)?;
    let auth = format!("Bearer {token}");
    let opts = management_options(store_dir, &st)?;
    let resp = post_json(
        &format!("{base}/api/acme/renew"),
        &[("Authorization", &auth)],
        &json!({}),
        &opts,
    )
    .map_err(|e| format!("Failed to trigger ACME renewal: {e}"))?;
    Ok(json!({
        "triggered": resp["triggered"].as_bool().unwrap_or(true),
        "url": base,
    }))
}

/// Mint a single-use fragment sign-in URL and optionally launch the browser.
/// Returns `(clean_url, login_url, launched, started)`.
pub fn mint_login_url(
    store_dir: &Path,
    project_root: Option<&Path>,
    start_if_stopped: bool,
    launch_browser: bool,
    board: bool,
) -> Result<(String, String, bool, bool), String> {
    let mut st = read_live_status(store_dir);
    let mut started = false;
    if !st.running {
        if !start_if_stopped {
            return Err("backmux web is not running.".into());
        }
        st = start_service(store_dir, project_root, None)?;
        started = true;
    }
    let clean_url = active_bound_open_url(&st)?;
    let token = read_operator_token_internal(store_dir)?;
    let auth = format!("Bearer {token}");
    let opts = management_options(store_dir, &st)?;
    let resp = post_json(
        &format!("{clean_url}/api/auth/mint-code"),
        &[("Authorization", &auth)],
        &json!({}),
        &opts,
    )
    .map_err(|e| format!("Failed to mint sign-in code: {e}"))?;
    let code = resp["code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Server did not return a sign-in code.".to_string())?;
    let path_part = if board && cfg!(feature = "ai") {
        "/board"
    } else {
        "/"
    };
    let login_url = format!("{clean_url}{path_part}#login={code}");
    let launched = if launch_browser {
        open_browser_url(&login_url).is_ok()
    } else {
        false
    };
    Ok((
        format!("{clean_url}{path_part}"),
        login_url,
        launched,
        started,
    ))
}

/// Concierge auto-login: optionally start `backmux web`, mint a single-use code
/// internally (never returned or logged), and launch the browser via `open_browser_url`.
pub fn open_authenticated(
    store_dir: &Path,
    project_root: Option<&Path>,
    start_if_stopped: bool,
    launch_browser: bool,
) -> Result<Value, String> {
    let (clean_url, _login_url, launched, started) = mint_login_url(
        store_dir,
        project_root,
        start_if_stopped,
        launch_browser,
        false,
    )?;
    let url = clean_url.trim_end_matches('/').to_string();
    Ok(json!({
        "url": url,
        "launched": launched,
        "started": started,
    }))
}

/// Sanitized snapshot of web config, live status, cert/ARI, token paths, and project Todo summary.
pub fn read_status_snapshot(store_dir: &Path, project_root: Option<&Path>) -> Value {
    let cfg = WebConfigFile::load(store_dir);
    let mut st = read_live_status(store_dir);
    if st.operator_token_path.is_none() {
        let op = read_operator_token_path(store_dir);
        if op.exists() {
            st.operator_token_path = Some(op.display().to_string());
        }
    }
    if st.viewer_token_path.is_none() {
        let vp = store_dir.join("web").join("viewer.token");
        if vp.exists() {
            st.viewer_token_path = Some(vp.display().to_string());
        }
    }
    let clean_url = active_bound_open_url(&st).ok();
    let todo_summary = project_root
        .and_then(Project::resolve)
        .map(|proj| {
            let api_cfg = crate::api::Config {
                store_dir: store_dir.to_path_buf(),
                caller: crate::api::CallerScope {
                    operator: true,
                    local_account: true,
                    cwd: Some(proj.root.clone()),
                    ..Default::default()
                },
                ..Default::default()
            };
            crate::api::Host::open(api_cfg)
                .ok()
                .and_then(|mut host| {
                    host.call("todo.status", json!({"limit": 1}), None)
                        .ok()
                        .map(|r| {
                            json!({
                                "project": proj.root.file_name().and_then(|n| n.to_str()).unwrap_or("project"),
                                "counts": r.body["data"]["counts"],
                                "supervisor_active": r.body["data"]["supervisor"]["active"],
                                "running": r.body["data"]["running"].as_array().map(|a| a.len()).unwrap_or(0),
                            })
                        })
                })
                .unwrap_or(Value::Null)
        })
        .unwrap_or(Value::Null);

    json!({
        "running": st.running,
        "pid": st.pid,
        "mode": if st.running { st.mode.as_str() } else { cfg.mode.as_str() },
        "tls": st.tls,
        "url": clean_url,
        "public_url": st.public_url,
        "status": st,
        "config": cfg,
        "todo": todo_summary,
    })
}

/// Apply partial JSON updates onto a `WebConfigFile`.
pub fn apply_config_patch(cfg: &mut WebConfigFile, args: &Value) -> Result<(), String> {
    if let Some(m) = args["mode"].as_str() {
        cfg.mode = match m {
            "http-only" => WebMode::HttpOnly,
            "edge" => WebMode::Edge,
            "reverse-proxy" => WebMode::ReverseProxy,
            other => return Err(format!("Unknown mode '{other}'.")),
        };
        // The API selects a single mode. Existing panel toggles otherwise
        // override this mode when building the child process arguments.
        cfg.local_enabled = Some(cfg.mode == WebMode::HttpOnly);
        cfg.remote_enabled = Some(cfg.mode == WebMode::Edge);
        cfg.proxy_enabled = Some(cfg.mode == WebMode::ReverseProxy);
        if cfg.mode == WebMode::HttpOnly {
            cfg.lan_addr = None;
        }
    }
    if let Some(v) = args["http_only_addr"].as_str() {
        cfg.http_only_addr = v.into();
        cfg.lan_addr = None;
    }
    if let Some(v) = args["http_addr"].as_str() {
        cfg.http_addr = v.into();
    }
    if let Some(v) = args["https_addr"].as_str() {
        cfg.https_addr = v.into();
    }
    if args.get("external_https_port").is_some() {
        cfg.external_https_port = args["external_https_port"].as_u64().map(|p| p as u16);
    }
    if let Some(v) = args["no_http_redirect"].as_bool() {
        cfg.no_http_redirect = v;
    }
    if let Some(arr) = args["domains"].as_array() {
        cfg.domains = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    if args.get("public_ip").is_some() {
        cfg.public_ip = args["public_ip"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some(v) = args["no_ip_cert"].as_bool() {
        cfg.no_ip_cert = v;
    }
    if let Some(v) = args["acme_production"].as_bool() {
        cfg.acme_production = v;
    }
    if args.get("acme_directory").is_some() {
        cfg.acme_directory = args["acme_directory"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if args.get("acme_ca_cert").is_some() {
        cfg.acme_ca_cert = args["acme_ca_cert"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if args.get("acme_email").is_some() {
        cfg.acme_email = args["acme_email"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from);
    }
    if let Some(v) = args["proxy_protocol"].as_bool() {
        cfg.proxy_protocol = v;
    }
    if let Some(arr) = args["trusted_proxies"].as_array() {
        cfg.trusted_proxies = arr
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(v) = args["self_signed"].as_bool() {
        cfg.self_signed = v;
    }
    cfg.validate()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_uses_bound_socket_and_rejects_unpublished_or_proxy_only_addresses() {
        let mut st = WebStatusFile {
            running: true,
            local_url: Some("http://127.0.0.1:8787".into()),
            https_addr: Some("[::]:9443".into()),
            ..Default::default()
        };
        assert_eq!(active_bound_open_url(&st).unwrap(), "https://[::1]:9443");
        st.https_addr = None;
        assert!(active_bound_open_url(&st).is_err());
        st.proxy_http_addr = Some("127.0.0.1:9000".into());
        assert!(active_bound_open_url(&st).unwrap_err().contains("upstream"));
        st.local_http_addr = Some("127.0.0.1:9001".into());
        assert_eq!(active_bound_open_url(&st).unwrap(), "http://127.0.0.1:9001");
        st.running = false;
        assert!(active_bound_open_url(&st).is_err());
    }

    #[test]
    fn api_mode_selects_the_requested_listener_after_panel_changes() {
        let mut cfg = WebConfigFile {
            lan_addr: Some("127.0.0.1:8443".parse().unwrap()),
            ..Default::default()
        };
        apply_config_patch(&mut cfg, &json!({"mode":"edge", "self_signed":true})).unwrap();
        assert!(cfg.is_remote_enabled() && !cfg.is_local_enabled() && !cfg.is_proxy_enabled());
        assert!(cfg
            .to_cli_args(None)
            .iter()
            .any(|arg| arg == "--remote-enabled"));
        let proxy = json!({"mode":"reverse-proxy","trusted_proxies":["127.0.0.1"]});
        apply_config_patch(&mut cfg, &proxy).unwrap();
        assert!(cfg.is_proxy_enabled() && !cfg.is_local_enabled() && !cfg.is_remote_enabled());
        apply_config_patch(&mut cfg, &json!({"mode":"http-only"})).unwrap();
        assert_eq!(cfg.to_cli_args(None), ["--http-only", "127.0.0.1:8787"]);
    }

    #[test]
    fn mint_code_and_open_never_leak_token_or_code() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let web_dir = dir.path().join("web");
        std::fs::create_dir_all(&web_dir).unwrap();
        let secret = "super-secret-operator-token-xyz";
        let code = "one-time-exchange-code-999";
        std::fs::write(web_dir.join("operator.token"), secret).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let st = WebStatusFile {
            pid: Some(std::process::id()),
            running: true,
            mode: WebMode::HttpOnly,
            tls: false,
            http_addr: Some(addr.to_string()),
            local_url: Some(format!("http://{addr}")),
            ..Default::default()
        };
        std::fs::write(
            web_dir.join("status.json"),
            serde_json::to_vec(&st).unwrap(),
        )
        .unwrap();

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.contains("POST /api/auth/mint-code"));
            assert!(req.contains(&format!("Bearer {secret}")));
            let body = serde_json::json!({"ok": true, "code": code}).to_string();
            let _ = write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });

        let out = open_authenticated(dir.path(), None, false, false).unwrap();
        server.join().unwrap();
        let rendered = out.to_string();
        assert!(!rendered.contains(secret), "token leaked: {rendered}");
        assert!(!rendered.contains(code), "exchange code leaked: {rendered}");
        assert_eq!(out["url"], format!("http://{addr}"));
        assert_eq!(out["launched"], false);
        assert_eq!(out["started"], false);
    }
}
