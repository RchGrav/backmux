//! HTTP/1.x forward proxy & `CONNECT` TLS-SNI-verified tunnel handler.

use std::fs::OpenOptions;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use crate::sandbox::allowlist::{normalize_host, resolve_and_validate, AllowList, ResolveError};
use crate::sandbox::body::{forward_request_body, BodyFraming, BodyOutcome};
use crate::sandbox::http_parse::{
    has_strict_crlf, parse_request_line, validate_and_rewrite_headers, ProxyTarget,
};
use crate::sandbox::relay::relay_with_policy;
use crate::sandbox::tls_sni::{parse_client_hello_sni, read_tls_client_hello, SniError};

const MAX_HEADER_BYTES: usize = 64 * 1024;
const HEADER_DEADLINE: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BLOCKED_LOG_BYTES: u64 = 1024 * 1024;

pub struct BlockedLog {
    path: PathBuf,
    full: bool,
}

/// Shared state passed to each proxy client handler thread.
pub struct ProxyContext {
    pub allowlist: Arc<RwLock<AllowList>>,
    pub generation: Arc<AtomicU64>,
    pub allow_loopback: bool,
    pub blocked_log: Arc<Mutex<Option<BlockedLog>>>,
}

fn sanitize_header_value(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_graphic() && *c != '\r' && *c != '\n')
        .take(253)
        .collect()
}

pub fn log_blocked(ctx: &ProxyContext, host: &str, reason: &str) {
    let Ok(mut guard) = ctx.blocked_log.lock() else {
        return;
    };
    let Some(log) = guard.as_mut() else {
        return;
    };
    if log.full {
        return;
    }
    let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log.path) else {
        return;
    };
    let cur_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if cur_len >= MAX_BLOCKED_LOG_BYTES {
        let _ = writeln!(f, "log full");
        log.full = true;
        return;
    }
    let clean = sanitize_header_value(host);
    let _ = writeln!(f, "blocked host={clean} reason={reason}");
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

fn recheck_policy(ctx: &ProxyContext, host: &str, cur_gen: &mut u64) -> bool {
    let latest = ctx.generation.load(Ordering::Acquire);
    if latest != *cur_gen {
        *cur_gen = latest;
        return ctx
            .allowlist
            .read()
            .map(|al| al.is_allowed(host))
            .unwrap_or(false);
    }
    true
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
    if !has_strict_crlf(head_str) {
        send_error(&mut client, 400, "Bad Request", None, "Malformed line ending\n");
        return;
    }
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
        send_error(&mut client, 403, "Forbidden", Some(host), "CONNECT is restricted to port 443\n");
        return;
    }
    if matches!(target, ProxyTarget::Http { .. }) && port != 80 && !ctx.allow_loopback {
        log_blocked(&ctx, host, "port_not_allowed");
        send_error(&mut client, 403, "Forbidden", Some(host), "HTTP is restricted to port 80\n");
        return;
    }

    let mut cur_gen = ctx.generation.load(Ordering::Acquire);
    let (allowed, exact_ip_allowed) = ctx
        .allowlist
        .read()
        .map(|al| (al.is_allowed(host), al.is_exact_ip_allowed(host)))
        .unwrap_or((false, false));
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
            if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
                return;
            }
            let _ = client.flush();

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
            match parse_client_hello_sni(&hello) {
                Ok(sni) => {
                    if normalize_host(&sni) != normalize_host(&host) {
                        log_blocked(&ctx, &host, "sni_mismatch");
                        return;
                    }
                }
                Err(SniError::MissingSni) if exact_ip_allowed => {}
                Err(SniError::EchNotAllowed) => {
                    log_blocked(&ctx, &host, "ech_not_allowed");
                    return;
                }
                Err(_) => {
                    log_blocked(&ctx, &host, "missing_or_invalid_sni");
                    return;
                }
            }

            if !recheck_policy(&ctx, &host, &mut cur_gen) {
                log_blocked(&ctx, &host, "revoked_before_upstream");
                return;
            }
            let mut upstream = match connect_any(&addrs) {
                Ok(s) => s,
                Err(_) => return,
            };
            if !recheck_policy(&ctx, &host, &mut cur_gen) {
                log_blocked(&ctx, &host, "revoked_before_upstream");
                return;
            }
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
            let validated = match validate_and_rewrite_headers(raw_headers, &host, port, &version) {
                Ok(v) => v,
                Err(msg) => {
                    send_error(&mut client, 400, "Bad Request", None, &format!("{msg}\n"));
                    return;
                }
            };
            if validated.body == BodyFraming::None && !leftover.is_empty() {
                send_error(&mut client, 400, "Bad Request", None, "Pipelined requests are not allowed\n");
                return;
            }
            if let BodyFraming::ContentLength(cl) = validated.body {
                if (leftover.len() as u64) > cl {
                    send_error(&mut client, 400, "Bad Request", None, "Extra bytes after Content-Length\n");
                    return;
                }
            }
            if !recheck_policy(&ctx, &host, &mut cur_gen) {
                log_blocked(&ctx, &host, "revoked_before_upstream");
                send_error(
                    &mut client,
                    403,
                    "Forbidden",
                    Some(&host),
                    &format!("Blocked by Backmux sandbox network policy: {}\n", sanitize_header_value(&host)),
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
            if !recheck_policy(&ctx, &host, &mut cur_gen) {
                log_blocked(&ctx, &host, "revoked_before_upstream");
                send_error(
                    &mut client,
                    403,
                    "Forbidden",
                    Some(&host),
                    &format!("Blocked by Backmux sandbox network policy: {}\n", sanitize_header_value(&host)),
                );
                return;
            }
            if upstream.write_all(req_out.as_bytes()).is_err() || upstream.flush().is_err() {
                return;
            }
            if validated.body != BodyFraming::None {
                let outcome = forward_request_body(
                    &mut client,
                    &mut upstream,
                    leftover,
                    validated.body,
                    &ctx,
                    &host,
                    &mut cur_gen,
                );
                if outcome == BodyOutcome::Closed {
                    return;
                }
            }
            // Relay response only (do NOT half-close upstream; Connection: close is already set).
            relay_with_policy(client, upstream, &ctx, &host, cur_gen, false);
        }
    }
}

/// Ensures `blocked.log` parent path is recorded safely.
pub fn init_blocked_log(sandbox_dir: &Path) -> Arc<Mutex<Option<BlockedLog>>> {
    Arc::new(Mutex::new(Some(BlockedLog {
        path: sandbox_dir.join("blocked.log"),
        full: false,
    })))
}
