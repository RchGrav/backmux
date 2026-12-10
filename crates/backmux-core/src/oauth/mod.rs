//! OAuth URL validation and loopback relay coordination for remote hosts.
//!
//! Validates incoming `https://` OAuth URLs so a remote process can only
//! request a loopback listener on `127.0.0.1`, `localhost`, or `[::1]` with
//! an unprivileged port (`1024..=65535`).

pub mod tunnel;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::oauth::tunnel::{TunnelListener, TunnelSink};

/// Default timeout for an OAuth relay session (5 minutes).
pub const DEFAULT_RELAY_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OAuthError {
    InvalidUrl(String),
    BindFailed(String),
    Io(String),
    Closed,
}

impl fmt::Display for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OAuthError::InvalidUrl(msg) => write!(f, "invalid OAuth URL: {msg}"),
            OAuthError::BindFailed(msg) => write!(f, "OAuth listener bind error: {msg}"),
            OAuthError::Io(msg) => write!(f, "OAuth relay I/O error: {msg}"),
            OAuthError::Closed => write!(f, "OAuth relay connection is closed"),
        }
    }
}

impl std::error::Error for OAuthError {}

/// Result of validating an incoming OAuth URL from a remote host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedOAuthUrl {
    pub url: String,
    pub redirect_host: String,
    pub redirect_port: u16,
}

/// Validates an OAuth sign-in URL from a remote process:
/// - Requires the `https://` scheme and no whitespace or control characters.
/// - Extracts and URL-decodes the `redirect_uri` query parameter.
/// - Requires `redirect_uri` to target `127.0.0.1`, `localhost`, or `[::1]`
///   with an explicit port in `1024..=65535`.
pub fn validate_oauth_url(raw_url: &str) -> Result<ValidatedOAuthUrl, OAuthError> {
    if raw_url.is_empty() {
        return Err(OAuthError::InvalidUrl("URL is empty".to_string()));
    }
    if raw_url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(OAuthError::InvalidUrl(
            "URL must not contain whitespace or control characters".to_string(),
        ));
    }
    let Some(prefix) = raw_url.get(..8) else {
        return Err(OAuthError::InvalidUrl(
            "URL must use the https:// scheme".to_string(),
        ));
    };
    if !prefix.eq_ignore_ascii_case("https://") {
        return Err(OAuthError::InvalidUrl(
            "URL must use the https:// scheme".to_string(),
        ));
    }

    let without_fragment = raw_url.split('#').next().unwrap_or(raw_url);
    let after_scheme = &without_fragment[8..];
    let authority = after_scheme
        .split(['/', '?'])
        .next()
        .unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err(OAuthError::InvalidUrl(
            "URL authority is empty or contains forbidden characters".to_string(),
        ));
    }

    let Some((_, query)) = without_fragment.split_once('?') else {
        return Err(OAuthError::InvalidUrl(
            "URL is missing a query string with redirect_uri".to_string(),
        ));
    };

    let raw_redirect = find_unique_query_param(query, "redirect_uri")?;
    let decoded_redirect = percent_decode(raw_redirect)?;
    let (redirect_host, redirect_port) = validate_loopback_redirect(&decoded_redirect)?;

    Ok(ValidatedOAuthUrl {
        url: raw_url.to_string(),
        redirect_host,
        redirect_port,
    })
}

const KNOWN_SIGNIN_HOSTS: &[&str] = &[
    "claude.ai", "console.anthropic.com", "auth.openai.com",
    "chatgpt.com", "accounts.google.com", "github.com",
];

/// Returns true if `raw_url` is a safe `https://` URL on a known harness OAuth
/// sign-in host with a non-empty path/query.
pub fn is_known_signin_url(raw_url: &str) -> bool {
    if raw_url.is_empty() || raw_url.len() > 8192 || raw_url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return false;
    }
    let Some(rest) = raw_url.strip_prefix("https://") else { return false };
    let without_fragment = rest.split('#').next().unwrap_or(rest);
    let Some((authority, path_and_query)) = without_fragment.split_once('/') else { return false };
    if authority.is_empty() || authority.contains('@') || path_and_query.is_empty() {
        return false;
    }
    let host = authority.split(':').next().unwrap_or(authority).to_ascii_lowercase();
    KNOWN_SIGNIN_HOSTS.contains(&host.as_str())
}

fn find_unique_query_param<'a>(query: &'a str, target_key: &str) -> Result<&'a str, OAuthError> {
    let mut found: Option<&'a str> = None;
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == target_key {
            if found.is_some() {
                return Err(OAuthError::InvalidUrl(format!(
                    "duplicate {target_key} query parameter"
                )));
            }
            found = Some(v);
        }
    }
    found.ok_or_else(|| {
        OAuthError::InvalidUrl(format!("query string is missing {target_key}"))
    })
}

fn percent_decode(input: &str) -> Result<String, OAuthError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(OAuthError::InvalidUrl(
                        "truncated percent-encoding in redirect_uri".to_string(),
                    ));
                }
                let hi = hex_val(bytes[i + 1])?;
                let lo = hex_val(bytes[i + 2])?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| {
        OAuthError::InvalidUrl("redirect_uri is not valid UTF-8 after decoding".to_string())
    })
}

fn hex_val(b: u8) -> Result<u8, OAuthError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(OAuthError::InvalidUrl(
            "invalid hex digit in percent-encoded redirect_uri".to_string(),
        )),
    }
}

fn validate_loopback_redirect(redirect_uri: &str) -> Result<(String, u16), OAuthError> {
    let rest = if let Some(p) = redirect_uri.get(..7) {
        if p.eq_ignore_ascii_case("http://") {
            &redirect_uri[7..]
        } else if redirect_uri
            .get(..8)
            .map(|s| s.eq_ignore_ascii_case("https://"))
            .unwrap_or(false)
        {
            &redirect_uri[8..]
        } else {
            return Err(OAuthError::InvalidUrl(
                "redirect_uri must use http:// or https://".to_string(),
            ));
        }
    } else {
        return Err(OAuthError::InvalidUrl(
            "redirect_uri must use http:// or https://".to_string(),
        ));
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(OAuthError::InvalidUrl(
            "redirect_uri must not contain userinfo".to_string(),
        ));
    }

    let (host, port_str) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6, port_part)) = after_bracket.split_once("]:") else {
            return Err(OAuthError::InvalidUrl(
                "IPv6 redirect_uri must include an explicit port".to_string(),
            ));
        };
        if ipv6 != "::1" {
            return Err(OAuthError::InvalidUrl(format!(
                "redirect_uri host [{ipv6}] is not a loopback address"
            )));
        }
        ("[::1]".to_string(), port_part)
    } else {
        let Some((h, port_part)) = authority.split_once(':') else {
            return Err(OAuthError::InvalidUrl(
                "redirect_uri must include an explicit port".to_string(),
            ));
        };
        if h != "127.0.0.1" && !h.eq_ignore_ascii_case("localhost") {
            return Err(OAuthError::InvalidUrl(format!(
                "redirect_uri host '{h}' is not loopback (expected 127.0.0.1, localhost, or [::1])"
            )));
        }
        (h.to_ascii_lowercase(), port_part)
    };

    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(OAuthError::InvalidUrl(format!(
            "invalid redirect_uri port '{port_str}'"
        )));
    }
    let port: u16 = port_str.parse().map_err(|_| {
        OAuthError::InvalidUrl(format!("invalid redirect_uri port '{port_str}'"))
    })?;
    if port < 1024 {
        return Err(OAuthError::InvalidUrl(format!(
            "redirect_uri port {port} is privileged (must be in 1024..=65535)"
        )));
    }
    Ok((host, port))
}

/// Active OAuth relay session: validates the URL, binds the loopback listener,
/// and bridges loopback connections through a `TunnelSink`.
pub struct RelaySession {
    listener: TunnelListener,
}

impl RelaySession {
    /// Starts a new relay session for `url`.
    pub fn start(
        url: &str,
        sink: Arc<dyn TunnelSink>,
        timeout: Duration,
    ) -> Result<Self, OAuthError> {
        let validated = validate_oauth_url(url)?;
        let listener = TunnelListener::bind(
            &validated.redirect_host,
            validated.redirect_port,
            sink,
            timeout,
        )?;
        Ok(Self { listener })
    }

    /// Starts a relay session using a pre-bound loopback listener (avoids bind-drop-rebind races).
    #[cfg(test)]
    pub(crate) fn start_with_listener(
        url: &str, primary: std::net::TcpListener, sink: Arc<dyn TunnelSink>, timeout: Duration,
    ) -> Result<Self, OAuthError> {
        let v = validate_oauth_url(url)?;
        let bound = primary.local_addr().map_err(|e| OAuthError::BindFailed(e.to_string()))?.port();
        if bound != v.redirect_port {
            return Err(OAuthError::BindFailed(format!("port {bound} != {}", v.redirect_port)));
        }
        Ok(Self { listener: TunnelListener::from_listener(primary, sink, timeout)? })
    }

    /// Starts a new relay session bound directly to loopback `port` (`>= 1024`),
    /// used when the remote shim reports a loopback listener via `SHIM_OAUTH_PORT`.
    pub fn start_port(port: u16, sink: Arc<dyn TunnelSink>, timeout: Duration) -> Result<Self, OAuthError> {
        if port < 1024 {
            return Err(OAuthError::InvalidUrl(format!("port {port} is privileged (must be in 1024..=65535)")));
        }
        Ok(Self { listener: TunnelListener::bind("localhost", port, sink, timeout)? })
    }

    pub fn local_port(&self) -> u16 { self.listener.port() }
    pub fn is_expired(&self) -> bool { self.listener.is_expired() }
    pub fn remaining_ms(&self) -> u64 { self.listener.remaining_ms() }
    pub fn send_remote_data(&self, conn_id: u32, data: &[u8]) -> Result<(), OAuthError> {
        self.listener.send_data(conn_id, data)
    }
    pub fn close_remote_conn(&self, conn_id: u32) { self.listener.close_conn(conn_id); }
    pub fn shutdown(&self) { self.listener.shutdown(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Mutex;
    use std::thread;

    #[test]
    fn validates_loopback_redirect_uris() {
        let u1 = validate_oauth_url(
            "https://accounts.example.com/authorize?client_id=abc&redirect_uri=http%3A%2F%2F127.0.0.1%3A8421%2Fcallback&state=xyz",
        )
        .unwrap();
        assert_eq!(u1.redirect_host, "127.0.0.1");
        assert_eq!(u1.redirect_port, 8421);

        let u2 = validate_oauth_url(
            "https://auth.example.com/login?redirect_uri=http://localhost:1455/cb",
        )
        .unwrap();
        assert_eq!(u2.redirect_host, "localhost");
        assert_eq!(u2.redirect_port, 1455);

        let u3 = validate_oauth_url(
            "https://auth.example.com/login?redirect_uri=http%3A%2F%2F%5B%3A%3A1%5D%3A65535%2Fcb",
        )
        .unwrap();
        assert_eq!(u3.redirect_host, "[::1]");
        assert_eq!(u3.redirect_port, 65535);
    }

    #[test]
    fn rejects_invalid_or_unsafe_oauth_urls() {
        let cases = [
            "http://accounts.example.com/auth?redirect_uri=http://127.0.0.1:8080/cb",
            "https://accounts.example.com/auth?redirect_uri=http://evil.com:8080/cb",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1@evil.com:8080/cb",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:80/cb",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:1023/cb",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1/cb",
            "https://accounts.example.com/auth?client_id=abc",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:8080/cb & calc",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:8080/cb&redirect_uri=https://evil.com/steal",
            "https://accounts.example.com/auth?redirect_uri=http://127.0.0.1:+8080/cb",
            "https://user@accounts.example.com/auth?redirect_uri=http://127.0.0.1:8080/cb",
            "https://accounts.example.com\\evil.com/auth?redirect_uri=http://127.0.0.1:8080/cb",
        ];
        for url in cases {
            assert!(
                validate_oauth_url(url).is_err(),
                "expected URL to be rejected: {url}"
            );
        }
    }

    #[test]
    fn end_to_end_loopback_relay_forwards_http_callback() {
        // 1. Spin up a mock remote OAuth callback HTTP server on an ephemeral port.
        let mock_server = TcpListener::bind("127.0.0.1:0").unwrap();
        let mock_port = mock_server.local_addr().unwrap().port();
        let received_req = Arc::new(Mutex::new(String::new()));
        let req_capture = Arc::clone(&received_req);

        let server_thread = thread::spawn(move || {
            let (mut conn, _) = mock_server.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = conn.read(&mut buf).unwrap();
            *req_capture.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
            let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 14\r\nConnection: close\r\n\r\nOAuth complete";
            conn.write_all(resp).unwrap();
            conn.flush().unwrap();
        });

        // Bind a free local port >= 1024 and hand the live TcpListener directly
        // to the relay (no drop-and-rebind TOCTOU race under parallel tests).
        let local_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let local_port = local_listener.local_addr().unwrap().port();
        assert!(local_port >= 1024);

        // 2. Build a TunnelSink that bridges each conn_id to the mock remote server.
        struct MockBridge {
            remote_port: u16,
            session: Mutex<Option<Arc<RelaySession>>>,
            remote_conns: Arc<Mutex<HashMap<u32, TcpStream>>>,
            done_tx: std::sync::mpsc::SyncSender<()>,
        }

        impl TunnelSink for MockBridge {
            fn on_open(&self, conn_id: u32, _port: u16) {
                let remote = TcpStream::connect(("127.0.0.1", self.remote_port)).unwrap();
                let mut reader = remote.try_clone().unwrap();
                self.remote_conns.lock().unwrap().insert(conn_id, remote);

                let session = self.session.lock().unwrap().clone().unwrap();
                thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = reader.read(&mut buf) {
                        if n == 0 {
                            break;
                        }
                        let _ = session.send_remote_data(conn_id, &buf[..n]);
                    }
                    session.close_remote_conn(conn_id);
                });
            }

            fn on_data(&self, conn_id: u32, data: &[u8]) {
                if let Some(mut remote) = self
                    .remote_conns
                    .lock()
                    .unwrap()
                    .get(&conn_id)
                    .and_then(|s| s.try_clone().ok())
                {
                    let _ = remote.write_all(data);
                    let _ = remote.flush();
                }
            }

            fn on_close(&self, conn_id: u32) {
                self.remote_conns.lock().unwrap().remove(&conn_id);
            }

            fn on_complete(&self) {
                let _ = self.done_tx.try_send(());
            }
        }

        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        let bridge = Arc::new(MockBridge {
            remote_port: mock_port,
            session: Mutex::new(None),
            remote_conns: Arc::new(Mutex::new(HashMap::new())),
            done_tx,
        });

        let url = format!(
            "https://auth.example.com/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A{local_port}%2Fcallback"
        );
        let session = RelaySession::start_with_listener(
            &url,
            local_listener,
            Arc::clone(&bridge) as Arc<dyn TunnelSink>,
            Duration::from_secs(10),
        )
        .unwrap();
        let session = Arc::new(session);
        *bridge.session.lock().unwrap() = Some(Arc::clone(&session));

        // 3. Simulate the local browser sending the OAuth callback GET request.
        let mut client = TcpStream::connect(("127.0.0.1", session.local_port())).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        client
            .write_all(b"GET /callback?code=abc&state=xyz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        client.flush().unwrap();

        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();

        server_thread.join().unwrap();
        done_rx.recv_timeout(Duration::from_millis(200)).expect("on_complete must wake promptly");
        assert!(session.is_expired());
        assert_eq!(session.remaining_ms(), 0);
        session.shutdown();

        assert!(
            received_req.lock().unwrap().starts_with("GET /callback?code=abc&state=xyz HTTP/1.1"),
            "unexpected server request: {}",
            received_req.lock().unwrap()
        );
        assert!(
            response.contains("HTTP/1.1 200 OK") && response.contains("OAuth complete"),
            "unexpected client response: {response}"
        );
    }
}
