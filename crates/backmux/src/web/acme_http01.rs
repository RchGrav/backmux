//! ACME HTTP-01 challenge listener (port 80 or unprivileged forwarded port).
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, RwLock};

/// Shared in-memory map from ACME HTTP-01 token to key authorization.
pub type ChallengeTokens = Arc<RwLock<HashMap<String, String>>>;

pub fn new_challenge_tokens() -> ChallengeTokens {
    Arc::new(RwLock::new(HashMap::new()))
}

/// Inserts an ACME HTTP-01 challenge token and automatically removes it on drop.
pub struct ChallengeTokenGuard {
    tokens: ChallengeTokens,
    token: String,
}

impl ChallengeTokenGuard {
    pub fn insert(tokens: ChallengeTokens, token: String, key_authorization: String) -> Self {
        {
            let mut map = tokens.write().unwrap_or_else(|p| p.into_inner());
            map.insert(token.clone(), key_authorization);
        }
        Self { tokens, token }
    }
}

impl Drop for ChallengeTokenGuard {
    fn drop(&mut self) {
        let mut map = self.tokens.write().unwrap_or_else(|p| p.into_inner());
        map.remove(&self.token);
    }
}

/// Settings for redirecting non-challenge HTTP requests to HTTPS.
#[derive(Clone, Debug)]
pub struct HttpsRedirectConfig {
    pub https_port: u16,
    pub fallback_host: String,
}

#[derive(Clone)]
struct Http01State {
    tokens: ChallengeTokens,
    redirect: Option<HttpsRedirectConfig>,
}

/// Build the lightweight Axum router serving `/.well-known/acme-challenge/{token}`
/// and optional `308 Permanent Redirect` responses to HTTPS.
pub fn build_http01_router(
    tokens: ChallengeTokens,
    redirect: Option<HttpsRedirectConfig>,
) -> Router {
    let state = Http01State { tokens, redirect };
    Router::new()
        .route("/.well-known/acme-challenge/{token}", get(serve_challenge))
        .route("/.well-known/backmux-http01", get(|| async { "Backmux HTTP-01" }))
        .fallback(redirect_or_404)
        .with_state(state)
}

async fn serve_challenge(
    State(state): State<Http01State>,
    Path(token): Path<String>,
) -> Response {
    let value = state
        .tokens
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .get(&token)
        .cloned();
    match value {
        Some(key_auth) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            key_auth,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "challenge token not found").into_response(),
    }
}

async fn redirect_or_404(
    State(state): State<Http01State>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let Some(cfg) = &state.redirect else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let raw_host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or(&cfg.fallback_host);
    let host_only = strip_port_preserving_ipv6(raw_host, &cfg.fallback_host);
    let path_and_query = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let location = if cfg.https_port == 443 {
        format!("https://{host_only}{path_and_query}")
    } else {
        format!("https://{host_only}:{}{path_and_query}", cfg.https_port)
    };
    match header::HeaderValue::from_str(&location) {
        Ok(val) => (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, val)], "").into_response(),
        Err(_) => (StatusCode::BAD_REQUEST, "invalid Host header").into_response(),
    }
}

/// Extract a sanitized hostname or bracketed IPv6 literal without any port suffix.
fn strip_port_preserving_ipv6(raw_host: &str, fallback: &str) -> String {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b <= 0x20 || matches!(b, b'/' | b'\\' | b'@' | b'?' | b'#')) {
        return fallback.to_string();
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ip_str, after)) = rest.split_once(']') {
            if ip_str.parse::<IpAddr>().is_ok()
                && (after.is_empty() || after.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok()))
            {
                return format!("[{ip_str}]");
            }
        }
        return fallback.to_string();
    }
    if trimmed.parse::<std::net::Ipv6Addr>().is_ok() {
        return format!("[{trimmed}]");
    }
    let host = match trimmed.rsplit_once(':') {
        Some((h, port)) if !h.contains(':') && port.parse::<u16>().is_ok() => h,
        _ => trimmed,
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return fallback.to_string();
    }
    host.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    async fn raw_get(addr: std::net::SocketAddr, path: &str, host: &str) -> String {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut out = String::new();
        stream.read_to_string(&mut out).await.unwrap();
        out
    }

    #[tokio::test]
    async fn serves_http01_token_and_redirects_other_requests() {
        let tokens = new_challenge_tokens();
        let router = build_http01_router(
            Arc::clone(&tokens),
            Some(HttpsRedirectConfig {
                https_port: 8443,
                fallback_host: "127.0.0.1".into(),
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let check = raw_get(addr, "/.well-known/backmux-http01", "example.org").await;
        assert!(check.ends_with("Backmux HTTP-01"), "{check}");
        let guard = ChallengeTokenGuard::insert(Arc::clone(&tokens), "tok123".into(), "tok123.thumb".into());
        let ok = raw_get(addr, "/.well-known/acme-challenge/tok123", "127.0.0.1").await;
        assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
        assert!(ok.ends_with("tok123.thumb"), "{ok}");

        let missing = raw_get(addr, "/.well-known/acme-challenge/unknown", "127.0.0.1").await;
        assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

        let redir = raw_get(addr, "/review?tab=fix", "todo.example.com:8080").await;
        assert!(redir.starts_with("HTTP/1.1 308"), "{redir}");
        assert!(
            redir
                .to_ascii_lowercase()
                .contains("location: https://todo.example.com:8443/review?tab=fix"),
            "{redir}"
        );

        drop(guard);
        let after_drop = raw_get(addr, "/.well-known/acme-challenge/tok123", "127.0.0.1").await;
        assert!(after_drop.starts_with("HTTP/1.1 404"), "{after_drop}");
        server.abort();
    }

    #[test]
    fn sanitizes_hosts_and_ipv6_literals() {
        assert_eq!(strip_port_preserving_ipv6("[::1]:80", "127.0.0.1"), "[::1]");
        assert_eq!(strip_port_preserving_ipv6("evil.com/phish", "127.0.0.1"), "127.0.0.1");
        assert_eq!(strip_port_preserving_ipv6("192.0.2.1:8080", "127.0.0.1"), "192.0.2.1");
    }
}
