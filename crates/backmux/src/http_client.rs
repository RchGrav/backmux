//! Shared synchronous HTTP client backed by `reqwest` on `rustls` (`ring`).
//!
//! Eliminates duplicate `ureq` and `aws-lc-rs` dependency stacks while keeping
//! synchronous callers safe even when invoked from inside an active Tokio runtime
//! (for example, Axum web UI handlers calling `api::Host`).
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, Response, Url};
use serde_json::Value;
use std::sync::{Once, OnceLock};
use std::time::Duration;

static RING_INIT: Once = Once::new();
static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Install the `ring` rustls crypto provider once per process.
#[allow(deprecated)]
pub fn ensure_ring_provider() {
    RING_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

pub(crate) fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create shared http_client tokio runtime")
    })
}

/// Run an async future synchronously without panicking inside an existing Tokio runtime.
pub fn run_sync<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send,
    T: Send,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| {
            s.spawn(|| runtime().block_on(fut))
                .join()
                .expect("http_client worker thread panicked")
        })
    } else {
        runtime().block_on(fut)
    }
}

/// Errors returned by synchronous HTTP requests.
#[derive(Debug)]
pub enum HttpError {
    Status(u16),
    Transport(String),
    TooLarge,
    Decode(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Status(code) => write!(f, "HTTP {code}"),
            Self::Transport(msg) => write!(f, "{msg}"),
            Self::TooLarge => write!(f, "response exceeds size limit"),
            Self::Decode(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for HttpError {}

/// Options controlling redirects, timeouts, proxy handling, and response bounds.
#[derive(Clone, Debug)]
pub struct RequestOpts {
    pub timeout: Duration,
    pub max_bytes: usize,
    pub no_proxy: bool,
    /// Allow invalid TLS certificates ONLY when the URL host is literally
    /// `127.0.0.1` or `::1` / `[::1]` (used for local `backmux web` management).
    pub accept_invalid_loopback_tls: bool,
    /// Optional private CA for this request only. Certificate and hostname checks stay enabled.
    pub root_ca_pem: Option<Vec<u8>>,
}

impl Default for RequestOpts {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
            max_bytes: 1024 * 1024,
            no_proxy: false,
            accept_invalid_loopback_tls: false,
            root_ca_pem: None,
        }
    }
}

fn is_literal_loopback(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    matches!(parsed.host_str(), Some("127.0.0.1" | "::1" | "[::1]"))
}

fn build_client(url: &str, opts: &RequestOpts) -> Result<Client, HttpError> {
    ensure_ring_provider();
    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(opts.timeout);
    if opts.no_proxy {
        builder = builder.no_proxy();
    }
    if let Some(pem) = &opts.root_ca_pem {
        let root = reqwest::Certificate::from_pem(pem)
            .map_err(|e| HttpError::Transport(e.to_string()))?;
        builder = builder.add_root_certificate(root);
    } else if opts.accept_invalid_loopback_tls && is_literal_loopback(url) {
        builder = builder.danger_accept_invalid_certs(true);
    }
    builder
        .build()
        .map_err(|e| HttpError::Transport(e.to_string()))
}

fn build_headers(headers: &[(&str, &str)]) -> Result<HeaderMap, HttpError> {
    let mut map = HeaderMap::new();
    for (k, v) in headers {
        let name =
            HeaderName::from_bytes(k.as_bytes()).map_err(|e| HttpError::Transport(e.to_string()))?;
        let val = HeaderValue::from_str(v).map_err(|e| HttpError::Transport(e.to_string()))?;
        map.insert(name, val);
    }
    Ok(map)
}

async fn read_bounded(mut resp: Response, max_bytes: usize) -> Result<Vec<u8>, HttpError> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            return Err(HttpError::TooLarge);
        }
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| HttpError::Transport(e.to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(HttpError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn send_sync(
    method: Method,
    url: &str,
    headers: &[(&str, &str)],
    query: &[(&str, &str)],
    json_body: Option<&Value>,
    opts: &RequestOpts,
) -> Result<Vec<u8>, HttpError> {
    let url_owned = url.to_owned();
    let hdr_owned: Vec<(String, String)> = headers
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let qry_owned: Vec<(String, String)> = query
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let body_owned = json_body.cloned();
    let opts = opts.clone();
    run_sync(async move {
        let client = build_client(&url_owned, &opts)?;
        let hdr_refs: Vec<(&str, &str)> = hdr_owned
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let mut target =
            Url::parse(&url_owned).map_err(|e| HttpError::Transport(e.to_string()))?;
        if !qry_owned.is_empty() {
            target
                .query_pairs_mut()
                .extend_pairs(qry_owned.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        }
        let mut req = client
            .request(method, target)
            .headers(build_headers(&hdr_refs)?);
        if let Some(body) = &body_owned {
            req = req.json(body);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| HttpError::Transport(e.to_string()))?;
        let status = resp.status();
        if !status.is_success() {
            return Err(HttpError::Status(status.as_u16()));
        }
        read_bounded(resp, opts.max_bytes).await
    })
}

pub fn get_text(
    url: &str,
    headers: &[(&str, &str)],
    query: &[(&str, &str)],
    opts: &RequestOpts,
) -> Result<String, HttpError> {
    let bytes = send_sync(Method::GET, url, headers, query, None, opts)?;
    String::from_utf8(bytes).map_err(|e| HttpError::Decode(e.to_string()))
}

pub fn get_json(
    url: &str,
    headers: &[(&str, &str)],
    query: &[(&str, &str)],
    opts: &RequestOpts,
) -> Result<Value, HttpError> {
    let bytes = send_sync(Method::GET, url, headers, query, None, opts)?;
    serde_json::from_slice(&bytes).map_err(|e| HttpError::Decode(e.to_string()))
}

pub fn post_json(
    url: &str,
    headers: &[(&str, &str)],
    body: &Value,
    opts: &RequestOpts,
) -> Result<Value, HttpError> {
    let bytes = send_sync(Method::POST, url, headers, &[], Some(body), opts)?;
    serde_json::from_slice(&bytes).map_err(|e| HttpError::Decode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve_once(status: &str, body: &str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_owned();
        let body = body.to_owned();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf);
            let _ = write!(
                sock,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        });
        format!("http://{addr}")
    }

    #[test]
    fn sync_get_post_and_nested_tokio_runtime() {
        let opts = RequestOpts {
            no_proxy: true,
            ..Default::default()
        };
        let url = serve_once("200 OK", r#"{"ok":true}"#);
        let got = get_json(&url, &[], &[], &opts).unwrap();
        assert_eq!(got, json!({"ok": true}));

        let url2 = serve_once("200 OK", r#"{"posted":1}"#);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let posted = rt.block_on(async {
            post_json(&url2, &[("X-Test", "1")], &json!({"a": 1}), &opts).unwrap()
        });
        assert_eq!(posted, json!({"posted": 1}));
    }

    #[test]
    fn enforces_size_limit_and_status_errors() {
        let url = serve_once("200 OK", &"x".repeat(200));
        let opts = RequestOpts {
            max_bytes: 32,
            no_proxy: true,
            ..Default::default()
        };
        assert!(matches!(get_text(&url, &[], &[], &opts), Err(HttpError::TooLarge)));

        let url_err = serve_once("401 Unauthorized", "nope");
        assert!(matches!(
            get_text(&url_err, &[], &[], &opts),
            Err(HttpError::Status(401))
        ));
        assert!(is_literal_loopback("https://127.0.0.1:8443/api"));
        assert!(is_literal_loopback("https://[::1]:8443/api"));
        assert!(!is_literal_loopback("https://example.com/api"));
    }
}
