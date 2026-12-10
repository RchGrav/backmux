//! HTTP/1.x forward proxy & `CONNECT` tunnel handler (no TLS MITM).

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use crate::sandbox::allowlist::{resolve_and_validate, AllowList, ResolveError};

const MAX_HEADER_BYTES: usize = 64 * 1024;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Shared state passed to each proxy client handler thread.
pub struct ProxyContext {
    pub allowlist: Arc<RwLock<AllowList>>,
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
    if !version.starts_with("HTTP/1.") {
        return Err("unsupported HTTP version");
    }
    if method.eq_ignore_ascii_case("CONNECT") {
        let (host, port) = parse_host_port(target, 443)?;
        return Ok(ProxyTarget::Connect { host, port });
    }
    // Absolute-URI form: http://host[:port][/path]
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

/// Strips hop-by-hop proxy headers and ensures `Host` and `Connection: close`.
pub fn filter_http_headers(raw_headers: &str, host: &str, port: u16) -> Vec<String> {
    let mut out = Vec::new();
    let mut has_host = false;
    for line in raw_headers.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:")
            || lower.starts_with("proxy-authorization:")
            || lower.starts_with("connection:")
        {
            continue;
        }
        if lower.starts_with("host:") {
            has_host = true;
        }
        out.push(line.to_string());
    }
    if !has_host {
        if port == 80 {
            out.push(format!("Host: {host}"));
        } else {
            out.push(format!("Host: {host}:{port}"));
        }
    }
    out.push("Connection: close".to_string());
    out
}

fn sanitize_header_value(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_graphic() && *c != '\r' && *c != '\n')
        .take(253)
        .collect()
}

fn log_blocked(ctx: &ProxyContext, host: &str, reason: &str) {
    let guard = match ctx.blocked_log.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(path) = guard.as_ref() else {
        return;
    };
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let clean = sanitize_header_value(host);
        let _ = writeln!(f, "blocked host={clean} reason={reason}");
    }
}

fn send_error(stream: &mut UnixStream, status: u16, reason: &str, blocked_host: Option<&str>, body: &str) {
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

fn read_request_head(stream: &mut UnixStream) -> io::Result<(Vec<u8>, usize)> {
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

fn relay_bidirectional(mut client: UnixStream, mut upstream: TcpStream) {
    let _ = client.set_read_timeout(None);
    let _ = client.set_write_timeout(None);
    let _ = upstream.set_read_timeout(None);
    let _ = upstream.set_write_timeout(None);

    let Ok(mut c_read) = client.try_clone() else {
        return;
    };
    let Ok(mut u_write) = upstream.try_clone() else {
        return;
    };

    let t = thread::spawn(move || {
        let _ = io::copy(&mut c_read, &mut u_write);
        let _ = u_write.shutdown(Shutdown::Write);
    });

    let _ = io::copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Write);
    let _ = t.join();
}

/// Handles one client connection on `proxy.sock`.
pub fn handle_client(mut client: UnixStream, ctx: Arc<ProxyContext>) {
    let _ = client.set_read_timeout(Some(HEADER_READ_TIMEOUT));
    let _ = client.set_write_timeout(Some(HEADER_READ_TIMEOUT));

    let (buf, head_end) = match read_request_head(&mut client) {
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

    let allowed = match ctx.allowlist.read() {
        Ok(al) => al.is_allowed(host),
        Err(_) => false,
    };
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

    let mut upstream = match connect_any(&addrs) {
        Ok(s) => s,
        Err(_) => {
            send_error(&mut client, 502, "Bad Gateway", None, "Upstream connection failed\n");
            return;
        }
    };

    let leftover = &buf[head_end..];
    match target {
        ProxyTarget::Connect { .. } => {
            if client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .is_err()
            {
                return;
            }
            let _ = client.flush();
            if !leftover.is_empty() && upstream.write_all(leftover).is_err() {
                return;
            }
            relay_bidirectional(client, upstream);
        }
        ProxyTarget::Http {
            method,
            host,
            port,
            path,
            version,
        } => {
            let headers = filter_http_headers(raw_headers, &host, port);
            let mut req_out = format!("{method} {path} {version}\r\n");
            for h in headers {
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
            relay_bidirectional(client, upstream);
        }
    }
}

/// Ensures `blocked.log` parent path is recorded safely.
pub fn init_blocked_log(sandbox_dir: &Path) -> Arc<Mutex<Option<std::path::PathBuf>>> {
    Arc::new(Mutex::new(Some(sandbox_dir.join("blocked.log"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_connect_and_http_requests() {
        assert_eq!(
            parse_request_line("CONNECT api.anthropic.com:443 HTTP/1.1"),
            Ok(ProxyTarget::Connect {
                host: "api.anthropic.com".to_string(),
                port: 443,
            })
        );
        assert_eq!(
            parse_request_line("CONNECT [2606:4700::1]:443 HTTP/1.1"),
            Ok(ProxyTarget::Connect {
                host: "2606:4700::1".to_string(),
                port: 443,
            })
        );
        assert_eq!(
            parse_request_line("GET http://example.com:8080/hello?x=1 HTTP/1.1"),
            Ok(ProxyTarget::Http {
                method: "GET".to_string(),
                host: "example.com".to_string(),
                port: 8080,
                path: "/hello?x=1".to_string(),
                version: "HTTP/1.1".to_string(),
            })
        );
        assert_eq!(
            parse_request_line("POST http://example.com HTTP/1.1"),
            Ok(ProxyTarget::Http {
                method: "POST".to_string(),
                host: "example.com".to_string(),
                port: 80,
                path: "/".to_string(),
                version: "HTTP/1.1".to_string(),
            })
        );
        assert!(parse_request_line("GET /relative HTTP/1.1").is_err());
        assert!(parse_request_line("GET http://user:pass@example.com/ HTTP/1.1").is_err());
    }

    #[test]
    fn strips_proxy_headers_and_adds_host() {
        let filtered = filter_http_headers(
            "User-Agent: test\r\nProxy-Connection: keep-alive\r\nProxy-Authorization: Basic abc\r\n",
            "example.com",
            8080,
        );
        assert!(filtered.contains(&"User-Agent: test".to_string()));
        assert!(filtered.contains(&"Host: example.com:8080".to_string()));
        assert!(filtered.contains(&"Connection: close".to_string()));
        assert!(!filtered.iter().any(|h| h.to_ascii_lowercase().starts_with("proxy-")));
    }
}
