//! HTTP/1.x forward proxy & `CONNECT` TLS-SNI-verified tunnel handler.

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::sandbox::allowlist::{normalize_host, resolve_and_validate, AllowList, ResolveError};
use crate::sandbox::relay::relay_with_policy;
use crate::sandbox::tls_sni::{parse_client_hello_sni, read_tls_client_hello};

const MAX_HEADER_BYTES: usize = 64 * 1024;
const HEADER_DEADLINE: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Shared state passed to each proxy client handler thread.
pub struct ProxyContext {
    pub allowlist: Arc<RwLock<AllowList>>,
    pub generation: Arc<AtomicU64>,
    pub allow_loopback: bool,
    pub blocked_log: Arc<Mutex<Option<std::path::PathBuf>>>,
}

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

#[derive(Debug, PartialEq, Eq)]
pub struct ValidatedHeaders {
    pub lines: Vec<String>,
    pub has_body: bool,
}

/// Validates and rewrites plain-HTTP headers:
/// - Refuses duplicate `Host` headers and any `Host` mismatching `url_host`.
/// - Refuses conflicting `Content-Length` + `Transfer-Encoding` or differing
///   duplicate `Content-Length` headers.
/// - Strips hop-by-hop headers and rewrites canonical `Host:` + `Connection: close`.
pub fn validate_and_rewrite_headers(
    raw_headers: &str,
    url_host: &str,
    url_port: u16,
) -> Result<ValidatedHeaders, &'static str> {
    let mut out = Vec::new();
    let mut host_seen = false;
    let mut content_length: Option<u64> = None;
    let mut has_te = false;
    let norm_url_host = normalize_host(url_host);

    for line in raw_headers.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        let Some(colon) = line.find(':') else {
            return Err("malformed HTTP header");
        };
        let name = line[..colon].trim();
        let val = line[colon + 1..].trim();
        let lower = name.to_ascii_lowercase();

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
                continue; // Always rewritten canonically below.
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
                has_te = true;
                out.push(line.to_string());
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

    if has_te && content_length.is_some() {
        return Err("conflicting Transfer-Encoding and Content-Length headers");
    }

    let host_hdr = if url_port == 80 {
        format!("Host: {url_host}")
    } else {
        format!("Host: {url_host}:{url_port}")
    };
    out.insert(0, host_hdr);
    out.push("Connection: close".to_string());

    let has_body = has_te || content_length.unwrap_or(0) > 0;
    Ok(ValidatedHeaders {
        lines: out,
        has_body,
    })
}

fn sanitize_header_value(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_graphic() && *c != '\r' && *c != '\n')
        .take(253)
        .collect()
}

fn log_blocked(ctx: &ProxyContext, host: &str, reason: &str) {
    let Ok(guard) = ctx.blocked_log.lock() else {
        return;
    };
    let Some(path) = guard.as_ref() else {
        return;
    };
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let clean = sanitize_header_value(host);
        let _ = writeln!(f, "blocked host={clean} reason={reason}");
    }
}

pub fn send_error(
    stream: &mut UnixStream,
    status: u16,
    reason: &str,
    blocked_host: Option<&str>,
    body: &str,
) {
    let mut resp = format!("HTTP/1.1 {status} {reason}\r\n");
    if let Some(h) = blocked_host {
        let clean = sanitize_header_value(h);
        resp.push_str(&format!("X-Backmux-Blocked: {clean}\r\n"));
    }
    resp.push_str("Content-Type: text/plain\r\n");
    resp.push_str(&format!("Content-Length: {}\r\n", body.len()));
    resp.push_str("Connection: close\r\n\r\n");
    resp.push_str(body);
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn read_request_head(stream: &mut UnixStream, deadline: Instant) -> io::Result<(Vec<u8>, usize)> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    loop {
        if let Some(pos) = find_header_end(&buf) {
            return Ok((buf, pos));
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request headers exceed limit",
            ));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "request header deadline exceeded",
            ));
        }
        let _ = stream.set_read_timeout(Some(deadline.saturating_duration_since(now)));
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF before end of headers",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
}

fn connect_any(addrs: &[SocketAddr]) -> io::Result<TcpStream> {
    let mut last_err = io::Error::new(io::ErrorKind::AddrNotAvailable, "no addresses");
    for sa in addrs {
        match TcpStream::connect_timeout(sa, CONNECT_TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Handles one client connection on `proxy.sock`.
pub fn handle_client(mut client: UnixStream, ctx: Arc<ProxyContext>) {
    let deadline = Instant::now() + HEADER_DEADLINE;
    let _ = client.set_write_timeout(Some(HEADER_DEADLINE));

    let (buf, head_end) = match read_request_head(&mut client, deadline) {
        Ok(v) => v,
        Err(_) => return,
    };
    let head_str = match std::str::from_utf8(&buf[..head_end - 4]) {
        Ok(s) => s,
        Err(_) => {
            send_error(&mut client, 400, "Bad Request", None, "Invalid UTF-8 headers\n");
            return;
        }
    };
    let (req_line, raw_headers) = match head_str.find("\r\n") {
        Some(i) => (&head_str[..i], &head_str[i + 2..]),
        None => (head_str, ""),
    };
    let target = match parse_request_line(req_line) {
        Ok(t) => t,
        Err(msg) => {
            send_error(&mut client, 400, "Bad Request", None, &format!("{msg}\n"));
            return;
        }
    };

    let (host, port) = match &target {
        ProxyTarget::Connect { host, port } => (host.as_str(), *port),
        ProxyTarget::Http { host, port, .. } => (host.as_str(), *port),
    };

    if matches!(target, ProxyTarget::Connect { .. }) && port != 443 && !ctx.allow_loopback {
        log_blocked(&ctx, host, "port_not_allowed");
        send_error(
            &mut client,
            403,
            "Forbidden",
            Some(host),
            "CONNECT is restricted to port 443\n",
        );
        return;
    }

    let cur_gen = ctx.generation.load(Ordering::Acquire);
    let allowed = ctx
        .allowlist
        .read()
        .map(|al| al.is_allowed(host))
        .unwrap_or(false);
    if !allowed {
        log_blocked(&ctx, host, "not_in_allowlist");
        send_error(
            &mut client,
            403,
            "Forbidden",
            Some(host),
            &format!("Blocked by Backmux sandbox network policy: {}\n", sanitize_header_value(host)),
        );
        return;
    }

    let addrs = match resolve_and_validate(host, port, ctx.allow_loopback) {
        Ok(a) => a,
        Err(ResolveError::SsrfBlocked(_)) => {
            log_blocked(&ctx, host, "ssrf_blocked");
            send_error(
                &mut client,
                403,
                "Forbidden",
                Some(host),
                &format!("Blocked by Backmux sandbox SSRF protection: {}\n", sanitize_header_value(host)),
            );
            return;
        }
        Err(ResolveError::DnsFailed(_)) => {
            send_error(&mut client, 502, "Bad Gateway", None, "Host resolution failed\n");
            return;
        }
    };

    let leftover = &buf[head_end..];
    match target {
        ProxyTarget::Connect { host, .. } => {
            if client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .is_err()
            {
                return;
            }
            let _ = client.flush();

            // Read TLS ClientHello and verify SNI matches CONNECT host BEFORE dialing upstream.
            let hello_deadline = Instant::now() + HEADER_DEADLINE;
            let Ok(c_for_timeout) = client.try_clone() else {
                return;
            };
            let mut set_to = |d: Duration| {
                let _ = c_for_timeout.set_read_timeout(Some(d));
            };
            let hello = match read_tls_client_hello(&mut client, &mut set_to, hello_deadline, leftover) {
                Ok(h) => h,
                Err(_) => {
                    log_blocked(&ctx, &host, "invalid_tls_hello");
                    return;
                }
            };
            let sni = match parse_client_hello_sni(&hello) {
                Ok(s) => s,
                Err(_) => {
                    log_blocked(&ctx, &host, "missing_or_invalid_sni");
                    return;
                }
            };
            if normalize_host(&sni) != normalize_host(&host) {
                log_blocked(&ctx, &host, "sni_mismatch");
                return;
            }

            let mut upstream = match connect_any(&addrs) {
                Ok(s) => s,
                Err(_) => return,
            };
            if upstream.write_all(&hello).is_err() || upstream.flush().is_err() {
                return;
            }
            relay_with_policy(client, upstream, &ctx, &host, cur_gen, true);
        }
        ProxyTarget::Http {
            method,
            host,
            port,
            path,
            version,
        } => {
            let validated = match validate_and_rewrite_headers(raw_headers, &host, port) {
                Ok(v) => v,
                Err(msg) => {
                    send_error(&mut client, 400, "Bad Request", None, &format!("{msg}\n"));
                    return;
                }
            };
            if !validated.has_body && !leftover.is_empty() {
                send_error(
                    &mut client,
                    400,
                    "Bad Request",
                    None,
                    "Pipelined requests are not allowed\n",
                );
                return;
            }
            let mut upstream = match connect_any(&addrs) {
                Ok(s) => s,
                Err(_) => {
                    send_error(&mut client, 502, "Bad Gateway", None, "Upstream connection failed\n");
                    return;
                }
            };
            let mut req_out = format!("{method} {path} {version}\r\n");
            for h in validated.lines {
                req_out.push_str(&h);
                req_out.push_str("\r\n");
            }
            req_out.push_str("\r\n");
            if upstream.write_all(req_out.as_bytes()).is_err() {
                return;
            }
            if !leftover.is_empty() && upstream.write_all(leftover).is_err() {
                return;
            }
            let _ = upstream.flush();
            relay_with_policy(client, upstream, &ctx, &host, cur_gen, validated.has_body);
        }
    }
}

/// Ensures `blocked.log` parent path is recorded safely.
pub fn init_blocked_log(sandbox_dir: &Path) -> Arc<Mutex<Option<std::path::PathBuf>>> {
    Arc::new(Mutex::new(Some(sandbox_dir.join("blocked.log"))))
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;
