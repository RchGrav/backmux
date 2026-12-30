//! Persistent local LAN Root CA (`<store_dir>/web/lan_ca.{crt,key}`) and
//! leaf server certificate issuance for trusted LAN HTTPS without browser warnings.
use super::acme::write_atomic_private;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa,
    Issuer, KeyIdMethod, KeyPair, KeyUsagePurpose, SanType,
};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::CertificateDer;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use time::{Duration, OffsetDateTime};

pub const LAN_CA_CERT_FILE: &str = "lan_ca.crt";
pub const LAN_CA_KEY_FILE: &str = "lan_ca.key";

pub fn lan_ca_paths(store_dir: &Path) -> (PathBuf, PathBuf) {
    let web_dir = store_dir.join("web");
    (
        web_dir.join(LAN_CA_CERT_FILE),
        web_dir.join(LAN_CA_KEY_FILE),
    )
}

/// Build the canonical `CertificateParams` for the persisted LAN Root CA.
fn build_ca_params() -> Result<CertificateParams, String> {
    let mut params = CertificateParams::new(Vec::<String>::new())
        .map_err(|e| format!("LAN CA params failed: {e}"))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Backmux Local LAN Root CA");
    dn.push(DnType::OrganizationName, "Backmux");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.use_authority_key_identifier_extension = true;
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::CrlSign,
    ];
    Ok(params)
}

fn cert_subject_key_identifier(cert_der: &[u8]) -> Option<Vec<u8>> {
    let (_, parsed) = x509_parser::parse_x509_certificate(cert_der).ok()?;
    parsed
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            x509_parser::extensions::ParsedExtension::SubjectKeyIdentifier(ski)
                if !ski.0.is_empty() =>
            {
                Some(ski.0.to_vec())
            }
            _ => None,
        })
}

/// Load the persisted LAN Root CA or generate a new 10-year ECDSA P-256 Root CA (`0600` key).
/// Automatically upgrades legacy pre-SKI Root CA certificates in place using the same key.
pub fn load_or_create_lan_ca(store_dir: &Path) -> Result<(String, String), String> {
    let (cert_path, key_path) = lan_ca_paths(store_dir);
    let existing_key = if cert_path.is_file() && key_path.is_file() {
        if let (Ok(cert_pem), Ok(key_pem)) = (
            std::fs::read_to_string(&cert_path),
            std::fs::read_to_string(&key_path),
        ) {
            if let (Ok(kp), Ok(der)) = (
                KeyPair::from_pem(&key_pem),
                CertificateDer::from_pem_slice(cert_pem.as_bytes()),
            ) {
                if cert_subject_key_identifier(der.as_ref()).is_some() {
                    return Ok((cert_pem, key_pem));
                }
                Some((kp, key_pem))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let (key, key_pem) = match existing_key {
        Some(pair) => pair,
        None => {
            let k =
                KeyPair::generate().map_err(|e| format!("LAN CA key generation failed: {e}"))?;
            let pem = k.serialize_pem();
            (k, pem)
        }
    };
    let mut params = build_ca_params()?;
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::hours(1);
    params.not_after = now + Duration::days(3650);
    let cert = params
        .self_signed(&key)
        .map_err(|e| format!("LAN CA self-sign failed: {e}"))?;
    let cert_pem = cert.pem();
    write_atomic_private(&cert_path, cert_pem.as_bytes())?;
    write_atomic_private(&key_path, key_pem.as_bytes())?;
    Ok((cert_pem, key_pem))
}

/// Issue a fresh ECDSA P-256 server leaf certificate chained to `<store_dir>/web/lan_ca.crt`.
/// Returns `(leaf_plus_ca_chain_pem, leaf_key_pem)`.
pub fn issue_lan_server_pem(
    store_dir: &Path,
    extra_sans: &[String],
) -> Result<(String, String), String> {
    let (ca_pem, ca_key_pem) = load_or_create_lan_ca(store_dir)?;
    let ca_key =
        KeyPair::from_pem(&ca_key_pem).map_err(|e| format!("Failed to parse LAN CA key: {e}"))?;
    let mut ca_params = build_ca_params()?;
    let ca_der = CertificateDer::from_pem_slice(ca_pem.as_bytes())
        .map_err(|e| format!("Failed to parse LAN CA certificate: {e}"))?;
    // Persisted roots may use a different identifier derivation. AKI must name
    // their actual SKI, not a freshly computed identifier for the same key.
    ca_params.key_identifier_method = KeyIdMethod::PreSpecified(
        cert_subject_key_identifier(ca_der.as_ref())
            .ok_or("LAN CA certificate is missing its subject key identifier")?,
    );
    let issuer = Issuer::new(ca_params, ca_key);

    let mut dns_set = BTreeSet::new();
    let mut ip_set = BTreeSet::new();
    dns_set.insert("localhost".to_string());
    ip_set.insert("127.0.0.1".parse::<IpAddr>().unwrap());
    ip_set.insert("::1".parse::<IpAddr>().unwrap());
    if let Some(host) = local_hostname() {
        dns_set.insert(host);
    }
    for ip in local_interface_ips(false) {
        ip_set.insert(ip);
    }
    for san in extra_sans {
        let s = san.trim();
        if s.is_empty() {
            continue;
        }
        if let Ok(ip) = s.parse::<IpAddr>() {
            ip_set.insert(ip);
        } else {
            dns_set.insert(s.to_ascii_lowercase());
        }
    }

    let mut params = CertificateParams::new(Vec::<String>::new())
        .map_err(|e| format!("LAN leaf params failed: {e}"))?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "Backmux LAN Server");
    params.distinguished_name = dn;
    // rcgen emits both SKI and CA:FALSE for an explicit end-entity certificate.
    params.is_ca = IsCa::ExplicitNoCa;
    params.use_authority_key_identifier_extension = true;
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    for d in dns_set {
        if let Ok(ia5) = d.try_into() {
            params.subject_alt_names.push(SanType::DnsName(ia5));
        }
    }
    for ip in ip_set {
        params.subject_alt_names.push(SanType::IpAddress(ip));
    }
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::hours(1);
    params.not_after = now + Duration::days(395);

    let leaf_key =
        KeyPair::generate().map_err(|e| format!("LAN leaf key generation failed: {e}"))?;
    let leaf_cert = params
        .signed_by(&leaf_key, &issuer)
        .map_err(|e| format!("LAN leaf certificate signing failed: {e}"))?;
    let mut chain = leaf_cert.pem();
    if !chain.ends_with('\n') {
        chain.push('\n');
    }
    chain.push_str(&ca_pem);
    Ok((chain, leaf_key.serialize_pem()))
}

/// SHA-256 hex fingerprint of the persisted LAN Root CA DER certificate.
pub fn ca_fingerprint_sha256(store_dir: &Path) -> Option<String> {
    let (cert_path, _) = lan_ca_paths(store_dir);
    let pem = std::fs::read(&cert_path).ok()?;
    let der = CertificateDer::from_pem_slice(&pem).ok()?;
    let mut h = Sha256::new();
    h.update(der.as_ref());
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn local_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let name = std::str::from_utf8(&buf[..end])
        .ok()?
        .trim()
        .to_ascii_lowercase();
    (!name.is_empty()).then_some(name)
}

#[cfg(unix)]
pub(crate) fn local_interface_ips(lan_only: bool) -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut ifaddrs: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut ifaddrs) } != 0 {
        return out;
    }
    let mut cur = ifaddrs;
    while !cur.is_null() {
        unsafe {
            let addr = (*cur).ifa_addr;
            if !addr.is_null()
                && (!lan_only
                    || ((*cur).ifa_flags as i32 & (libc::IFF_LOOPBACK | libc::IFF_UP))
                        == libc::IFF_UP)
            {
                match (*addr).sa_family as i32 {
                    libc::AF_INET => {
                        let sin = &*(addr as *const libc::sockaddr_in);
                        let ip = std::net::Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                        if !ip.is_unspecified() {
                            out.push(IpAddr::V4(ip));
                        }
                    }
                    libc::AF_INET6 => {
                        let sin6 = &*(addr as *const libc::sockaddr_in6);
                        let ip = std::net::Ipv6Addr::from(sin6.sin6_addr.s6_addr);
                        // Exclude link-local fe80:: without zone IDs from SANs.
                        if !ip.is_unspecified() && (ip.segments()[0] & 0xffc0) != 0xfe80 {
                            out.push(IpAddr::V6(ip));
                        }
                    }
                    _ => {}
                }
            }
            cur = (*cur).ifa_next;
        }
    }
    unsafe { libc::freeifaddrs(ifaddrs) };
    out
}

#[cfg(not(unix))]
pub(crate) fn local_interface_ips(_: bool) -> Vec<IpAddr> {
    Vec::new()
}

#[cfg(test)]
#[path = "lan_ca_tests.rs"]
mod tests;
