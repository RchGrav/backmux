//! TLS certificate verification (System/LAN-CA and pinned leaf SPKI),
//! leaf SPKI SHA-256 extraction, and HTTPS/WSS stream opening.
use super::roster::TlsTrustPolicy;
use super::{ct_eq, hex_decode_32};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use x509_parser::parse_x509_certificate;

/// Extract SHA-256 of the X.509 SubjectPublicKeyInfo from a DER leaf certificate.
pub fn extract_der_spki_sha256(cert_der: &[u8]) -> Result<[u8; 32], String> {
    let (_, cert) =
        parse_x509_certificate(cert_der).map_err(|e| format!("invalid X.509 cert: {e}"))?;
    let spki = cert.public_key().raw;
    Ok(Sha256::digest(spki).into())
}

#[derive(Debug)]
struct PinnedSpkiVerifier {
    expected: Option<[u8; 32]>,
    observed: Arc<Mutex<Option<[u8; 32]>>>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for PinnedSpkiVerifier {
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
        if let Some(exp) = self.expected {
            if !ct_eq(&exp, &spki) {
                return Err(TlsError::General("pinned TLS SPKI mismatch".into()));
            }
        }
        *self.observed.lock().unwrap_or_else(|p| p.into_inner()) = Some(spki);
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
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

#[derive(Debug)]
struct ObservingCaVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    observed: Arc<Mutex<Option<[u8; 32]>>>,
}

impl ServerCertVerifier for ObservingCaVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let ok = self
            .inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now)?;
        if let Ok(spki) = extract_der_spki_sha256(end_entity.as_ref()) {
            *self.observed.lock().unwrap_or_else(|p| p.into_inner()) = Some(spki);
        }
        Ok(ok)
    }

    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.inner.verify_tls12_signature(m, c, d)
    }

    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        d: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.inner.verify_tls13_signature(m, c, d)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

type ObservedSpki = Arc<Mutex<Option<[u8; 32]>>>;

fn build_tls_connector(
    trust: &TlsTrustPolicy,
    allow_tofu_unpinned: bool,
) -> Result<(TlsConnector, ObservedSpki), String> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let observed = Arc::new(Mutex::new(None));
    let verifier: Arc<dyn ServerCertVerifier> = match trust {
        TlsTrustPolicy::PinnedSpki { spki_sha256 } => {
            let exp = hex_decode_32(spki_sha256)?;
            Arc::new(PinnedSpkiVerifier {
                expected: Some(exp),
                observed: Arc::clone(&observed),
                provider: Arc::clone(&provider),
            })
        }
        TlsTrustPolicy::SystemOrLanCa { ca_pem } => {
            let mut roots = RootCertStore::empty();
            if let Some(pem) = ca_pem.as_deref().filter(|s| !s.trim().is_empty()) {
                for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
                    let c = cert.map_err(|e| format!("invalid CA PEM: {e}"))?;
                    roots.add(c).map_err(|e| format!("CA root error: {e}"))?;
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
            if allow_tofu_unpinned && roots.is_empty() {
                Arc::new(PinnedSpkiVerifier {
                    expected: None,
                    observed: Arc::clone(&observed),
                    provider: Arc::clone(&provider),
                })
            } else {
                let inner = rustls::client::WebPkiServerVerifier::builder_with_provider(
                    Arc::new(roots),
                    Arc::clone(&provider),
                )
                .build()
                .map_err(|e| format!("WebPki verifier error: {e}"))?;
                Arc::new(ObservingCaVerifier {
                    inner,
                    observed: Arc::clone(&observed),
                })
            }
        }
    };
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("TLS config error: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok((TlsConnector::from(Arc::new(cfg)), observed))
}

#[derive(Debug)]
pub(super) struct ParsedUrl {
    pub(super) tls: bool,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) path: String,
}

pub(super) fn parse_peer_url(raw: &str, default_path: &str) -> Result<ParsedUrl, String> {
    let (tls, rest) = if let Some(r) = raw
        .strip_prefix("https://")
        .or_else(|| raw.strip_prefix("wss://"))
    {
        (true, r)
    } else if let Some(r) = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("ws://"))
    {
        (false, r)
    } else {
        return Err(format!("peer URL must use https:// or wss:// (got '{raw}')"));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, default_path),
    };
    let (host, port) = if let Some(a) = authority.strip_prefix('[') {
        let end = a.find(']').ok_or("unterminated IPv6 literal")?;
        let h = a[..end].to_string();
        let p = match a[end + 1..].strip_prefix(':') {
            Some(ps) => ps.parse::<u16>().map_err(|_| "invalid port")?,
            None => {
                if tls {
                    443
                } else {
                    80
                }
            }
        };
        (h, p)
    } else if let Some((h, ps)) = authority.rsplit_once(':') {
        (h.to_string(), ps.parse::<u16>().map_err(|_| "invalid port")?)
    } else {
        (authority.to_string(), if tls { 443 } else { 80 })
    };
    if !tls && !matches!(host.as_str(), "127.0.0.1" | "::1" | "localhost") {
        return Err("plain ws:// / http:// peer links are permitted only on loopback".into());
    }
    Ok(ParsedUrl {
        tls,
        host,
        port,
        path: path.to_string(),
    })
}

pub(super) trait AsyncIo: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> AsyncIo for T {}

pub(super) async fn open_stream(
    url: &ParsedUrl,
    trust: &TlsTrustPolicy,
    allow_tofu_unpinned: bool,
) -> Result<(Box<dyn AsyncIo>, Option<[u8; 32]>), String> {
    let tcp = TcpStream::connect((url.host.as_str(), url.port))
        .await
        .map_err(|e| format!("cannot connect {}:{}: {e}", url.host, url.port))?;
    let _ = tcp.set_nodelay(true);
    if !url.tls {
        return Ok((Box::new(tcp), None));
    }
    let (connector, observed) = build_tls_connector(trust, allow_tofu_unpinned)?;
    let sni = ServerName::try_from(url.host.clone())
        .map_err(|_| format!("invalid TLS server name '{}'", url.host))?;
    let tls = connector
        .connect(sni, tcp)
        .await
        .map_err(|e| format!("TLS handshake failed: {e}"))?;
    let spki = *observed.lock().unwrap_or_else(|p| p.into_inner());
    Ok((Box::new(tls), spki))
}

pub(super) async fn http_json_call(
    url_raw: &str,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    trust: &TlsTrustPolicy,
    allow_tofu: bool,
) -> Result<(u16, Vec<u8>, Option<[u8; 32]>), String> {
    let url = parse_peer_url(url_raw, path)?;
    let (mut io, spki) = open_stream(&url, trust, allow_tofu).await?;
    let body_bytes = body.unwrap_or(&[]);
    let hdr = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        url.host, url.port, body_bytes.len()
    );
    io.write_all(hdr.as_bytes()).await.map_err(|e| e.to_string())?;
    if !body_bytes.is_empty() {
        io.write_all(body_bytes).await.map_err(|e| e.to_string())?;
    }
    io.flush().await.map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    io.take(512 * 1024)
        .read_to_end(&mut resp)
        .await
        .map_err(|e| e.to_string())?;
    let split = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("malformed HTTP response")?;
    let head = String::from_utf8_lossy(&resp[..split]);
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("missing HTTP status")?;
    Ok((status, resp[split + 4..].to_vec(), spki))
}
