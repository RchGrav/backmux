//! Dynamic TLS certificate resolver supporting atomic SNI and IP-fallback swaps.
use instant_acme::CertificateIdentifier;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, Der, PrivateKeyDer};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use x509_parser::extensions::{GeneralName, ParsedExtension};
use x509_parser::parse_x509_certificate;

/// Parsed certificate metadata alongside its ready-to-serve `CertifiedKey`.
#[derive(Clone, Debug)]
pub struct LoadedCert {
    pub key: Arc<CertifiedKey>,
    pub not_after_unix: i64,
    pub dns_names: Vec<String>,
    pub ip_addrs: Vec<IpAddr>,
    pub cert_id: Option<CertificateIdentifier<'static>>,
}

impl LoadedCert {
    pub fn remaining_validity(&self, now: SystemTime) -> Duration {
        let now_unix = now
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let secs = self.not_after_unix.saturating_sub(now_unix);
        Duration::from_secs(secs.max(0) as u64)
    }

    pub fn is_valid_at(&self, now: SystemTime) -> bool {
        self.remaining_validity(now) > Duration::ZERO
    }
}

/// Immutable snapshot swapped atomically during certificate issuance and renewal.
#[derive(Clone, Default, Debug)]
struct CertSnapshot {
    sni_map: HashMap<String, Arc<CertifiedKey>>,
    ip_fallback: Option<Arc<CertifiedKey>>,
}

/// Thread-safe `ResolvesServerCert` store using copy-on-write `Arc` snapshots.
///
/// Active HTTP and WebSocket streams hold their negotiated TLS state independently;
/// swapping either slot never blocks established connections or leaks the IP cert
/// for unknown SNI hostnames.
#[derive(Debug, Default)]
pub struct DynamicCertResolver {
    snapshot: RwLock<Arc<CertSnapshot>>,
}

impl DynamicCertResolver {
    pub fn new() -> Self {
        Self::default()
    }

    /// Normalize an SNI hostname for case-insensitive lookup.
    pub fn normalize_sni(name: &str) -> String {
        name.trim_end_matches('.').to_ascii_lowercase()
    }

    /// Resolve a certificate given an optional SNI value:
    /// - `Some(sni)`: case-insensitive FQDN lookup (never falls back to IP cert).
    /// - `None`: returns the IP fallback cert (raw IP HTTPS omits SNI per RFC 6066).
    pub fn resolve_sni(&self, server_name: Option<&str>) -> Option<Arc<CertifiedKey>> {
        let snap = {
            let guard = self
                .snapshot
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Arc::clone(&guard)
        };
        match server_name {
            Some(sni) => {
                let normalized = Self::normalize_sni(sni);
                if let Some(ck) = snap.sni_map.get(&normalized) {
                    return Some(Arc::clone(ck));
                }
                if let Some((_, parent)) = normalized.split_once('.') {
                    let wildcard = format!("*.{parent}");
                    if let Some(ck) = snap.sni_map.get(&wildcard) {
                        return Some(Arc::clone(ck));
                    }
                }
                None
            }
            None => snap.ip_fallback.as_ref().map(Arc::clone),
        }
    }

    /// Atomically replace the fallback IP certificate slot.
    pub fn set_ip_fallback(&self, cert: Option<Arc<CertifiedKey>>) {
        let mut guard = self
            .snapshot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut next = (**guard).clone();
        next.ip_fallback = cert;
        *guard = Arc::new(next);
    }

    /// Atomically insert or replace FQDN entries for every covered hostname.
    pub fn set_fqdn_certs(&self, hostnames: &[String], cert: Arc<CertifiedKey>) {
        if hostnames.is_empty() {
            return;
        }
        let mut guard = self
            .snapshot
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut next = (**guard).clone();
        for host in hostnames {
            next.sni_map
                .insert(Self::normalize_sni(host), Arc::clone(&cert));
        }
        *guard = Arc::new(next);
    }

    pub fn has_ip_fallback(&self) -> bool {
        self.snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .ip_fallback
            .is_some()
    }

    pub fn has_fqdn(&self, host: &str) -> bool {
        let normalized = Self::normalize_sni(host);
        self.snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .sni_map
            .contains_key(&normalized)
    }

    pub fn loaded_domains(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .snapshot
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .sni_map
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    }
}

impl ResolvesServerCert for DynamicCertResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.resolve_sni(client_hello.server_name())
    }
}

/// Pure-Rust `ring` crypto provider (no OpenSSL/C dependencies).
#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Ensure the ring crypto provider is installed for rustls once per process.
pub fn ensure_ring_provider() {
    let _ = ring_provider().install_default();
}

/// Parse PEM certificate chain and private key into a `CertifiedKey` and metadata.
pub fn load_certified_key_from_pem(
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<LoadedCert, String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Failed to parse certificate PEM: {e}"))?;
    if certs.is_empty() {
        return Err("Certificate PEM contains no certificates.".into());
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem)
        .map_err(|e| format!("Failed to parse private key PEM: {e}"))?;
    let certified = CertifiedKey::from_der(certs.clone(), key, &ring_provider())
        .map_err(|e| format!("Certificate and private key could not be loaded: {e}"))?;

    let (_, parsed) = parse_x509_certificate(certs[0].as_ref())
        .map_err(|e| format!("Failed to parse leaf X.509 certificate: {e}"))?;
    let not_after_unix = parsed.validity().not_after.timestamp();

    let mut dns_names = Vec::new();
    let mut ip_addrs = Vec::new();
    let mut cert_id = None;
    for ext in parsed.iter_extensions() {
        match ext.parsed_extension() {
            ParsedExtension::SubjectAlternativeName(san) => {
                for name in &san.general_names {
                    match name {
                        GeneralName::DNSName(d) => {
                            dns_names.push(DynamicCertResolver::normalize_sni(d));
                        }
                        GeneralName::IPAddress(bytes) => {
                            if bytes.len() == 4 {
                                let octets: [u8; 4] = (*bytes).try_into().unwrap();
                                ip_addrs.push(IpAddr::from(octets));
                            } else if bytes.len() == 16 {
                                let octets: [u8; 16] = (*bytes).try_into().unwrap();
                                ip_addrs.push(IpAddr::from(octets));
                            }
                        }
                        _ => {}
                    }
                }
            }
            ParsedExtension::AuthorityKeyIdentifier(aki) => {
                if let Some(id) = aki.key_identifier.as_ref() {
                    cert_id = Some(
                        CertificateIdentifier::new(
                            Der::from_slice(id.0),
                            Der::from_slice(parsed.tbs_certificate.raw_serial()),
                        )
                        .into_owned(),
                    );
                }
            }
            _ => {}
        }
    }

    Ok(LoadedCert {
        key: Arc::new(certified),
        not_after_unix,
        dns_names,
        ip_addrs,
        cert_id,
    })
}

/// Build a `rustls::ServerConfig` with the dynamic resolver and ALPN for HTTP/2 and HTTP/1.1.
pub fn build_server_config(resolver: Arc<DynamicCertResolver>) -> Arc<rustls::ServerConfig> {
    let provider = Arc::new(ring_provider());
    let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports TLS 1.2 and TLS 1.3")
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Arc::new(cfg)
}

/// Generate an in-memory self-signed ECDSA P-256 certificate and private key for local testing.
pub fn generate_self_signed_pem(sans: &[String]) -> Result<(String, String), String> {
    let certified = rcgen::generate_simple_self_signed(sans.to_vec())
        .map_err(|e| format!("self-signed certificate generation failed: {e}"))?;
    Ok((certified.cert.pem(), certified.signing_key.serialize_pem()))
}

#[cfg(test)]
pub(crate) mod test_certs {
    use super::*;
    use rcgen::{CertificateParams, KeyPair, SanType};
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, ClientConnection, RootCertStore, ServerConnection};
    use std::io::{Read, Write};

    pub(crate) fn make_self_signed(sans: Vec<SanType>) -> (String, String, CertificateDer<'static>) {
        let mut params = CertificateParams::default();
        params.subject_alt_names = sans;
        let key_pair = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let cert = params.self_signed(&key_pair).unwrap();
        (cert.pem(), key_pair.serialize_pem(), cert.der().clone())
    }

    fn run_handshake(
        server_cfg: Arc<rustls::ServerConfig>,
        root_der: CertificateDer<'static>,
        server_name: ServerName<'static>,
    ) -> Result<Option<Vec<u8>>, rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(root_der).unwrap();
        let client_cfg = Arc::new(
            ClientConfig::builder_with_provider(Arc::new(ring_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        let mut client = ClientConnection::new(client_cfg, server_name)?;
        let mut server = ServerConnection::new(server_cfg)?;
        let mut buf = Vec::new();
        for _ in 0..16 {
            if !client.is_handshaking() && !server.is_handshaking() {
                break;
            }
            if client.wants_write() {
                buf.clear();
                client.write_tls(&mut buf).unwrap();
                server.read_tls(&mut buf.as_slice()).unwrap();
                server.process_new_packets()?;
            }
            if server.wants_write() {
                buf.clear();
                server.write_tls(&mut buf).unwrap();
                client.read_tls(&mut buf.as_slice()).unwrap();
                client.process_new_packets()?;
            }
        }
        let mut out = Vec::new();
        let _ = server.reader().read_to_end(&mut out);
        let _ = client.writer().write(&[]);
        Ok(server
            .peer_certificates()
            .and_then(|c| c.first())
            .map(|c| c.as_ref().to_vec())
            .or_else(|| Some(Vec::new())))
    }

    #[test]
    fn resolver_handles_matching_sni_missing_sni_and_unknown_sni() {
        let resolver = Arc::new(DynamicCertResolver::new());
        let (fqdn_pem, fqdn_key, fqdn_der) = make_self_signed(vec![SanType::DnsName(
            "example.com".try_into().unwrap(),
        )]);
        let (ip_pem, ip_key, ip_der) = make_self_signed(vec![SanType::IpAddress(
            IpAddr::from([127, 0, 0, 1]),
        )]);
        let fqdn_loaded = load_certified_key_from_pem(fqdn_pem.as_bytes(), fqdn_key.as_bytes())
            .expect("load fqdn");
        let ip_loaded =
            load_certified_key_from_pem(ip_pem.as_bytes(), ip_key.as_bytes()).expect("load ip");
        assert!(fqdn_loaded.dns_names.contains(&"example.com".to_string()));
        assert!(ip_loaded.ip_addrs.contains(&IpAddr::from([127, 0, 0, 1])));

        resolver.set_fqdn_certs(&["example.com".into()], Arc::clone(&fqdn_loaded.key));
        resolver.set_ip_fallback(Some(Arc::clone(&ip_loaded.key)));

        // Direct unit checks on resolve_sni.
        let hit_lower = resolver.resolve_sni(Some("example.com")).expect("fqdn hit");
        let hit_upper = resolver
            .resolve_sni(Some("EXAMPLE.COM."))
            .expect("case-insensitive fqdn hit");
        assert!(Arc::ptr_eq(&hit_lower, &fqdn_loaded.key));
        assert!(Arc::ptr_eq(&hit_upper, &fqdn_loaded.key));

        let hit_none = resolver.resolve_sni(None).expect("ip fallback hit");
        assert!(Arc::ptr_eq(&hit_none, &ip_loaded.key));

        assert!(
            resolver.resolve_sni(Some("other.example.com")).is_none(),
            "unknown SNI must return None instead of leaking the IP cert"
        );

        // Full TLS handshakes verifying RFC 6066 raw IP (no SNI), FQDN SNI, and rejection.
        let server_cfg = build_server_config(resolver);
        assert!(run_handshake(
            Arc::clone(&server_cfg),
            fqdn_der,
            ServerName::try_from("example.com").unwrap(),
        )
        .is_ok());
        assert!(run_handshake(
            Arc::clone(&server_cfg),
            ip_der.clone(),
            ServerName::IpAddress(IpAddr::from([127, 0, 0, 1]).into()),
        )
        .is_ok());
        assert!(
            run_handshake(
                server_cfg,
                ip_der,
                ServerName::try_from("other.example.com").unwrap(),
            )
            .is_err(),
            "unknown SNI handshake must fail cleanly"
        );
    }
}
