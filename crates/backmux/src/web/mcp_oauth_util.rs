//! OAuth input, encoding and request-origin helpers.
use super::{WebState, SUPPORTED_SCOPES};
use crate::web::manage::local_base_url;
use crate::web::state::WebConfigFile;
use axum::http::{header, HeaderMap};
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub(crate) fn random_hex(n_bytes: usize) -> String {
    let mut buf = vec![0u8; n_bytes];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn sha256_hex(input: &str) -> String {
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn ct_eq_str(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn parse_urlencoded(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in raw.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hi = (bytes[i + 1] as char).to_digit(16);
                let lo = (bytes[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push(((h << 4) | l) as u8);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn is_valid_redirect_uri(uri: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(uri.trim()) else {
        return false;
    };
    if parsed.fragment().is_some()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || uri != uri.trim()
    {
        return false;
    }
    match parsed.scheme() {
        "https" => parsed.host_str().is_some_and(|h| !h.is_empty()),
        "http" => matches!(
            parsed.host_str(),
            Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
        ),
        _ => false,
    }
}

pub(crate) fn normalize_scopes(raw: Option<&str>) -> Result<String, &'static str> {
    let requested = raw.unwrap_or("todo:read").trim();
    if requested.is_empty() {
        return Err("Request at least one Todo scope.");
    }
    let mut out = Vec::new();
    for token in requested.split_whitespace() {
        if !SUPPORTED_SCOPES.contains(&token) {
            return Err("Unsupported Todo scope.");
        }
        if !out.contains(&token) {
            out.push(token);
        }
    }
    // Roles are cumulative; disclose all implied permissions on the consent page.
    if out.contains(&"todo:decide") && !out.contains(&"todo:write") {
        out.push("todo:write");
    }
    if !out.contains(&"todo:read") {
        out.insert(0, "todo:read");
    }
    Ok(out.join(" "))
}

/// Compute the external/local request origin (`https://host` or `http://127.0.0.1:port`).
pub fn request_origin(state: &WebState, headers: &HeaderMap) -> String {
    let scheme = if state.tls_active
        || (!state.trusted_proxies.is_empty()
            && headers
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|p| p.eq_ignore_ascii_case("https")))
    {
        "https"
    } else {
        "http"
    };
    if let Some(host) = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| {
            !h.is_empty()
                && !h
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '/' | '@' | '\"' | '\\' | '?' | '#'))
        })
    {
        return format!("{scheme}://{host}");
    }
    let st = state.status.snapshot();
    let cfg = WebConfigFile::load(&state.store_dir);
    local_base_url(&st, &cfg)
}

pub(crate) fn html_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn append_query_params(base_uri: &str, params: &[(&str, &str)]) -> String {
    let mut url = base_uri.to_string();
    let mut sep = if url.contains('?') { '&' } else { '?' };
    for &(k, v) in params {
        if v.is_empty() && k == "state" {
            continue;
        }
        url.push(sep);
        sep = '&';
        url.push_str(&percent_encode_component(k));
        url.push('=');
        url.push_str(&percent_encode_component(v));
    }
    url
}

pub(crate) fn parse_body_params(headers: &HeaderMap, body: &[u8]) -> HashMap<String, String> {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if ct.contains("application/json") {
        if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(body) {
            return obj
                .into_iter()
                .map(|(k, v)| {
                    let s = v
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| v.to_string());
                    (k, s)
                })
                .collect();
        }
    }
    parse_urlencoded(&String::from_utf8_lossy(body))
}
