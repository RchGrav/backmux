//! Strict RFC 9112 HTTP/1.x proxy request-line and header parser/rewriter.

use crate::sandbox::allowlist::normalize_host;
use crate::sandbox::body::BodyFraming;

#[derive(Debug, PartialEq, Eq)]
pub enum ProxyTarget {
    Connect {
        host: String,
        port: u16,
    },
    Http {
        method: String,
        host: String,
        port: u16,
        path: String,
        version: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub struct ValidatedHeaders {
    pub lines: Vec<String>,
    pub body: BodyFraming,
}

/// Parses an HTTP proxy request line into either `CONNECT` or an origin-bound HTTP request.
pub fn parse_request_line(line: &str) -> Result<ProxyTarget, &'static str> {
    let mut parts = line.split_whitespace();
    let method = parts.next().ok_or("missing method")?;
    let target = parts.next().ok_or("missing request target")?;
    let version = parts.next().ok_or("missing HTTP version")?;
    if parts.next().is_some() {
        return Err("malformed request line");
    }
    if !version.starts_with("HTTP/1.") {
        return Err("unsupported HTTP version");
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        if target.contains('@') {
            return Err("userinfo not allowed in CONNECT target");
        }
        let (host, port) = parse_host_port(target, 443)?;
        return Ok(ProxyTarget::Connect { host, port });
    }
    let rest = target
        .strip_prefix("http://")
        .or_else(|| target.strip_prefix("HTTP://"))
        .ok_or("plain proxy requests must use http:// absolute-URI")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err("userinfo not allowed in proxy URI");
    }
    let (host, port) = parse_host_port(authority, 80)?;
    Ok(ProxyTarget::Http {
        method: method.to_string(),
        host,
        port,
        path: path.to_string(),
        version: version.to_string(),
    })
}

/// Parses `host`, `host:port`, `[ipv6]`, or `[ipv6]:port`.
pub fn parse_host_port(authority: &str, default_port: u16) -> Result<(String, u16), &'static str> {
    if authority.is_empty() {
        return Err("empty host");
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']').ok_or("unclosed IPv6 bracket")?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            default_port
        } else if let Some(pstr) = after.strip_prefix(':') {
            pstr.parse::<u16>().map_err(|_| "invalid port")?
        } else {
            return Err("invalid authority after IPv6 literal");
        };
        if port == 0 {
            return Err("invalid port 0");
        }
        return Ok((host.to_string(), port));
    }
    if let Some(colon) = authority.rfind(':') {
        let host = &authority[..colon];
        let pstr = &authority[colon + 1..];
        if host.is_empty() {
            return Err("empty host");
        }
        let port = pstr.parse::<u16>().map_err(|_| "invalid port")?;
        if port == 0 {
            return Err("invalid port 0");
        }
        return Ok((host.to_string(), port));
    }
    Ok((authority.to_string(), default_port))
}

pub fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

/// Verifies that `head` contains no bare `\n` or bare `\r` (strict RFC 9112 CRLF).
pub fn has_strict_crlf(head: &str) -> bool {
    let bytes = head.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' && (i == 0 || bytes[i - 1] != b'\r') {
            return false;
        }
        if b == b'\r' && (i + 1 >= bytes.len() || bytes[i + 1] != b'\n') {
            return false;
        }
    }
    true
}

/// Validates and rewrites plain-HTTP headers per RFC 9112:
/// - Refuses bare LF/CR, obs-fold lines, and whitespace before `:`.
/// - Refuses duplicate `Host` headers and any `Host` mismatching `url_host`.
/// - Refuses conflicting `Content-Length` + `Transfer-Encoding`, differing
///   duplicate `Content-Length`, and non-`chunked` `Transfer-Encoding`.
/// - Rewrites canonical `Host:` (with `[...]` for IPv6) + `Connection: close`.
pub fn validate_and_rewrite_headers(
    raw_headers: &str,
    url_host: &str,
    url_port: u16,
    version: &str,
) -> Result<ValidatedHeaders, &'static str> {
    if !has_strict_crlf(raw_headers) {
        return Err("bare LF or CR in headers");
    }
    let mut out = Vec::new();
    let mut host_seen = false;
    let mut content_length: Option<u64> = None;
    let mut has_chunked = false;
    let norm_url_host = normalize_host(url_host);

    for line in raw_headers.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err("obs-fold header continuation not allowed");
        }
        let Some(colon) = line.find(':') else {
            return Err("malformed HTTP header");
        };
        let raw_name = &line[..colon];
        if raw_name.is_empty() || !raw_name.bytes().all(is_tchar) {
            return Err("invalid HTTP header name");
        }
        let val = line[colon + 1..].trim();
        let lower = raw_name.to_ascii_lowercase();

        match lower.as_str() {
            "host" => {
                if host_seen {
                    return Err("duplicate Host header");
                }
                host_seen = true;
                let (hdr_host, _) = parse_host_port(val, url_port).map_err(|_| "invalid Host header")?;
                if normalize_host(&hdr_host) != norm_url_host {
                    return Err("Host header does not match request URL");
                }
                continue;
            }
            "content-length" => {
                let cl = val.parse::<u64>().map_err(|_| "invalid Content-Length")?;
                if let Some(prev) = content_length {
                    if prev != cl {
                        return Err("conflicting Content-Length headers");
                    }
                    continue;
                }
                content_length = Some(cl);
                out.push(format!("Content-Length: {cl}"));
                continue;
            }
            "transfer-encoding" => {
                if !val.eq_ignore_ascii_case("chunked") || has_chunked {
                    return Err("unsupported Transfer-Encoding");
                }
                has_chunked = true;
                out.push("Transfer-Encoding: chunked".to_string());
                continue;
            }
            "proxy-connection"
            | "proxy-authorization"
            | "connection"
            | "keep-alive"
            | "te"
            | "upgrade" => continue,
            _ => out.push(line.to_string()),
        }
    }

    if has_chunked && version == "HTTP/1.0" {
        return Err("Transfer-Encoding not allowed in HTTP/1.0");
    }
    if has_chunked && content_length.is_some() {
        return Err("conflicting Transfer-Encoding and Content-Length headers");
    }

    let formatted_host = if url_host.contains(':') {
        format!("[{url_host}]")
    } else {
        url_host.to_string()
    };
    let host_hdr = if url_port == 80 {
        format!("Host: {formatted_host}")
    } else {
        format!("Host: {formatted_host}:{url_port}")
    };
    out.insert(0, host_hdr);
    out.push("Connection: close".to_string());

    let body = if has_chunked {
        BodyFraming::Chunked
    } else if let Some(cl) = content_length {
        if cl > 0 {
            BodyFraming::ContentLength(cl)
        } else {
            BodyFraming::None
        }
    } else {
        BodyFraming::None
    };

    Ok(ValidatedHeaders { lines: out, body })
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
