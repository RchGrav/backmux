//! Authenticated `127.0.0.1:<port>` loopback HTTP + WebSocket relay to a paired
//! LAN HTTPS Backmux server (`#198` / `A3` `desktop-helper-loopback` route).
//!
//! All upstream connections use strict `WebPkiServerVerifier` TLS validation
//! against the paired host's Root CA (`SKI`+`AKI` RFC 5280 chain) and enforce
//! loopback-only `Origin` checking before attaching the paired-device bearer credential.
use crate::peer_mesh::transport_wss::extract_der_spki_sha256;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio_rustls::TlsConnector;

#[derive(Clone, Debug)]
pub struct ParsedHttpsTarget {
    pub host: String,
    pub port: u16,
    pub authority: String,
}

pub fn parse_https_target(raw: &str) -> Result<ParsedHttpsTarget, String> {
    let rest = raw
        .trim()
        .strip_prefix("https://")
        .ok_or_else(|| format!("Server URL must start with https:// (got '{raw}')."))?;
    let authority_part = rest.split('/').next().unwrap_or(rest).trim();
    if authority_part.is_empty() {
        return Err("Server URL is missing host.".into());
    }
    let (host, port) = if let Some(a) = authority_part.strip_prefix('[') {
        let end = a.find(']').ok_or("Unterminated IPv6 bracket in URL.")?;
        let h = a[..end].to_string();
        let p = match a[end + 1..].strip_prefix(':') {
            Some(ps) => ps.parse::<u16>().map_err(|_| "Invalid port in URL.")?,
            None => 443,
        };
        (h, p)
    } else if let Some((h, ps)) = authority_part.rsplit_once(':') {
        (
            h.to_string(),
            ps.parse::<u16>().map_err(|_| "Invalid port in URL.")?,
        )
    } else {
        (authority_part.to_string(), 443)
    };
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Ok(ParsedHttpsTarget {
        host,
        port,
        authority,
    })
}

#[derive(Debug)]
struct FirstContactSpkiObserver {
    observed: Arc<Mutex<Option<String>>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for FirstContactSpkiObserver {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let spki = extract_der_spki_sha256(end_entity.as_ref())
            .map_err(|_| TlsError::General("invalid server certificate SPKI".into()))?;
        let hex: String = spki.iter().map(|b| format!("{b:02x}")).collect();
        let mut observed = self.observed.lock().unwrap_or_else(|p| p.into_inner());
        if observed.as_ref().is_some_and(|first| first != &hex) {
            return Err(TlsError::General(
                "server certificate changed during pairing".into(),
            ));
        }
        *observed = Some(hex);
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            msg,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            msg,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub type ObservedSpkiHex = Arc<Mutex<Option<String>>>;

/// Build a first-contact `TlsConnector` that records the peer leaf `SPKI` SHA-256 hex
/// so the subsequent `SPAKE2+` proof cryptographically binds that exact `SPKI`.
pub fn build_spki_observing_connector() -> Result<(TlsConnector, ObservedSpkiHex), String> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let observed = Arc::new(Mutex::new(None));
    let verifier = Arc::new(FirstContactSpkiObserver {
        observed: Arc::clone(&observed),
        provider: Arc::clone(&provider),
    });
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS config error: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok((TlsConnector::from(Arc::new(cfg)), observed))
}

/// Build a strict RFC 5280 `WebPkiServerVerifier` `TlsConnector` trusting `ca_pem`
/// (or system roots if `ca_pem` is `None`).
pub fn build_verified_connector(ca_pem: Option<&str>) -> Result<TlsConnector, String> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = RootCertStore::empty();
    if let Some(pem) = ca_pem.filter(|s| !s.trim().is_empty()) {
        for item in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let der = item.map_err(|e| format!("Invalid LAN CA PEM: {e}"))?;
            roots
                .add(der)
                .map_err(|e| format!("Invalid LAN CA root: {e}"))?;
        }
    } else {
        for p in [
            "/etc/ssl/cert.pem",
            "/etc/ssl/certs/ca-certificates.crt",
            "/etc/pki/tls/certs/ca-bundle.crt",
        ] {
            if let Ok(iter) = CertificateDer::pem_file_iter(p) {
                for c in iter.flatten() {
                    let _ = roots.add(c);
                }
                if !roots.is_empty() {
                    break;
                }
            }
        }
    }
    if roots.is_empty() {
        return Err(
            "No trusted Root CA certificates available for verified TLS connection.".into(),
        );
    }
    let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::clone(&provider),
    )
    .build()
    .map_err(|e| format!("WebPki verifier build failed: {e}"))?;
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS config error: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsConnector::from(Arc::new(cfg)))
}

pub async fn https_json_post(
    connector: &TlsConnector,
    target: &ParsedHttpsTarget,
    path: &str,
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    tokio::time::timeout(
        std::time::Duration::from_secs(15),
        post_response(connector, target, path, body),
    )
    .await
    .map_err(|_| format!("Pairing request to {} timed out.", target.authority))?
}

async fn post_response(
    connector: &TlsConnector,
    target: &ParsedHttpsTarget,
    path: &str,
    body: &[u8],
) -> Result<(u16, Vec<u8>), String> {
    let tcp = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|e| format!("Cannot connect to {}:{}: {e}", target.host, target.port))?;
    let _ = tcp.set_nodelay(true);
    let sni = ServerName::try_from(target.host.clone())
        .map_err(|_| format!("Invalid TLS server name '{}'", target.host))?;
    let mut tls = connector
        .connect(sni, tcp)
        .await
        .map_err(|e| format!("TLS handshake with {} failed: {e}", target.authority))?;
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nOrigin: https://{}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        target.authority,
        target.authority,
        body.len()
    );
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    tls.write_all(body).await.map_err(|e| e.to_string())?;
    tls.flush().await.map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    (&mut tls)
        .take(512 * 1024)
        .read_to_end(&mut resp)
        .await
        .map_err(|e| e.to_string())?;
    let split = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("Malformed HTTP response from server.")?;
    let head = String::from_utf8_lossy(&resp[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("Missing HTTP status code.")?;
    Ok((status, decode_http_body(&head, &resp[split + 4..])))
}

fn decode_http_body(head: &str, raw: &[u8]) -> Vec<u8> {
    let is_chunked = head.lines().any(|l| {
        l.to_ascii_lowercase().starts_with("transfer-encoding:")
            && l.to_ascii_lowercase().contains("chunked")
    });
    if !is_chunked {
        return raw.to_vec();
    }
    let mut out = Vec::new();
    let mut cur = raw;
    while let Some(pos) = cur.windows(2).position(|w| w == b"\r\n") {
        let len_str = std::str::from_utf8(&cur[..pos]).unwrap_or("").trim();
        let hex_part = len_str.split(';').next().unwrap_or("");
        let Ok(chunk_len) = usize::from_str_radix(hex_part, 16) else {
            break;
        };
        cur = &cur[pos + 2..];
        if chunk_len == 0 || cur.len() < chunk_len {
            break;
        }
        out.extend_from_slice(&cur[..chunk_len]);
        cur = &cur[(chunk_len + 2).min(cur.len())..];
    }
    out
}

fn allowed_relay_origin(origin: &str, relay_port: u16) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    o == format!("http://127.0.0.1:{relay_port}")
        || o == format!("http://localhost:{relay_port}")
        || o == format!("http://[::1]:{relay_port}")
}

/// Serve the authenticated local loopback HTTP + WebSocket relay until `shutdown_rx` changes.
pub async fn serve_loopback_relay(
    listener: TcpListener,
    relay_addr: SocketAddr,
    connector: TlsConnector,
    target: ParsedHttpsTarget,
    bearer_cred: Arc<String>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), String> {
    let relay_port = relay_addr.port();
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => break,
            _ = connections.join_next(), if !connections.is_empty() => {},
            accepted = listener.accept() => {
                let (client, peer) = accepted.map_err(|e| e.to_string())?;
                if !peer.ip().is_loopback() {
                    continue;
                }
                let conn = connector.clone();
                let tgt = target.clone();
                let cred = Arc::clone(&bearer_cred);
                if connections.len() >= 64 { continue; }
                let mut cancelled = shutdown_rx.clone();
                connections.spawn(async move {
                    tokio::select! {
                        _ = cancelled.changed() => {},
                        _ = relay_one_connection(client, relay_port, conn, tgt, cred) => {},
                    }
                });
            }
        }
    }
    connections.abort_all();
    while connections.join_next().await.is_some() {}
    Ok(())
}

async fn relay_one_connection(
    mut client: TcpStream,
    relay_port: u16,
    connector: TlsConnector,
    target: ParsedHttpsTarget,
    bearer_cred: Arc<String>,
) -> Result<(), String> {
    let _ = client.set_nodelay(true);
    let mut req_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let hdr_end = loop {
        let n = client.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        req_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = req_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if req_buf.len() > 32 * 1024 {
            return Err("request header too large".into());
        }
    };
    let head_str = String::from_utf8_lossy(&req_buf[..hdr_end]).into_owned();
    let mut lines = head_str.lines();
    let req_line = lines.next().ok_or("empty request")?;
    let mut content_len = 0usize;
    let mut is_ws = false;
    let mut valid_host = false;
    let mut passthrough_headers = Vec::new();
    for line in lines {
        let Some((name, val)) = line.split_once(':') else {
            continue;
        };
        let low = name.trim().to_ascii_lowercase();
        let v = val.trim();
        match low.as_str() {
            "host" => {
                valid_host = allowed_relay_origin(&format!("http://{v}"), relay_port);
            }
            "sec-fetch-site" if v == "cross-site" => {
                reject_relay(&mut client).await;
                return Ok(());
            }
            "transfer-encoding" => {
                reject_relay(&mut client).await;
                return Ok(());
            }
            "origin" => {
                if !allowed_relay_origin(v, relay_port) {
                    let _ = client
                        .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 25\r\nConnection: close\r\n\r\nCross-origin relay denied.")
                        .await;
                    return Ok(());
                }
            }
            "content-length" => {
                content_len = v.parse::<usize>().map_err(|_| "Invalid Content-Length")?;
                if content_len > 4 * 1024 * 1024 {
                    return Err("Request body too large".into());
                }
                passthrough_headers.push(format!("Content-Length: {content_len}"));
            }
            "upgrade" if v.eq_ignore_ascii_case("websocket") => {
                is_ws = true;
            }
            "authorization" | "connection" | "cookie" | "forwarded" | "x-forwarded-for"
            | "x-forwarded-host" | "x-forwarded-proto" => {}
            _ => passthrough_headers.push(format!("{}: {v}", name.trim())),
        }
    }
    if !valid_host {
        reject_relay(&mut client).await;
        return Ok(());
    }
    let body_start = hdr_end + 4;
    while req_buf.len() < body_start + content_len {
        let n = client.read(&mut tmp).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("Incomplete request body".into());
        }
        req_buf.extend_from_slice(&tmp[..n]);
    }

    let tcp = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|e| e.to_string())?;
    let _ = tcp.set_nodelay(true);
    let sni = ServerName::try_from(target.host.clone()).map_err(|_| "bad SNI")?;
    let mut upstream = connector
        .connect(sni, tcp)
        .await
        .map_err(|e| e.to_string())?;

    let mut out_hdr = format!(
        "{req_line}\r\nHost: {}\r\nOrigin: https://{}\r\nAuthorization: Bearer {}\r\n",
        target.authority, target.authority, bearer_cred
    );
    if is_ws {
        out_hdr.push_str("Connection: Upgrade\r\nUpgrade: websocket\r\n");
    } else {
        out_hdr.push_str("Connection: close\r\n");
    }
    for h in passthrough_headers {
        out_hdr.push_str(&h);
        out_hdr.push_str("\r\n");
    }
    out_hdr.push_str("\r\n");

    upstream
        .write_all(out_hdr.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    if req_buf.len() > body_start {
        upstream
            .write_all(&req_buf[body_start..body_start + content_len])
            .await
            .map_err(|e| e.to_string())?;
    }
    upstream.flush().await.map_err(|e| e.to_string())?;

    if is_ws {
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    } else {
        let _ = tokio::io::copy(&mut upstream, &mut client).await;
    }
    Ok(())
}

async fn reject_relay(client: &mut TcpStream) {
    let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 25\r\nConnection: close\r\n\r\nCross-origin relay denied.").await;
}
