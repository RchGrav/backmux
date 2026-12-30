//! Persisted Phase 1 web authentication config, network-tier classification,
//! startup bind policy, and off-LAN verified-TLS gate.
//!
//! File lives at `<store_dir>/web/auth_config.json` with mode `0600`.
//! Stores ONLY `SPAKE2+` `(w0, L)` verifier material, OIDC metadata/allowlists,
//! and WebAuthn public keys — never plaintext passwords or client secrets.
use super::acme::write_atomic_private;
use super::server::ServerConfig;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, RwLock};

pub const AUTH_CONFIG_FILE: &str = "auth_config.json";
pub const DEFAULT_PBKDF2_ITERS: u32 = 210_000;

/// RFC 9383 `SPAKE2+-P256-SHA256-HKDF-SHA256-HMAC-SHA256` verifier record.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Spake2Verifier {
    pub salt_hex: String,
    pub pbkdf2_iters: u32,
    pub w0_hex: String,
    pub l_point_hex: String,
    pub updated_unix: u64,
}

/// Optional OAuth 2.0 / OpenID Connect configuration for domain-tier sign-in.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OidcConfig {
    pub enabled: bool,
    pub issuer: String,
    pub client_id: String,
    pub client_secret_vault: Option<String>,
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub jwks_uri: Option<String>,
    pub allowed_subs: Vec<String>,
    pub allowed_emails: Vec<String>,
}

/// Registered FIDO2 / WebAuthn passkey credential.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebAuthnCred {
    pub id_b64url: String,
    pub label: String,
    pub cose_alg: i32,
    pub public_key_hex: String,
    pub sign_count: u32,
    pub created_unix: u64,
}

/// Whether WebAuthn is optional standalone/passwordless or required after OAuth.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Fido2Mode {
    #[default]
    Optional,
    RequiredWithOauth,
}

impl Fido2Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Optional => "optional",
            Self::RequiredWithOauth => "required-2fa",
        }
    }
}

/// Full persisted authentication configuration (`<store_dir>/web/auth_config.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebAuthConfig {
    pub spake2: Option<Spake2Verifier>,
    pub oidc: OidcConfig,
    pub webauthn_creds: Vec<WebAuthnCred>,
    pub fido2_mode: Fido2Mode,
    /// Enabled when `Local network -> Pair device` has minted a 7-word `SPAKE2+` pairing
    /// invitation or paired devices exist, permitting LAN-CA (`--self-signed`) binds without
    /// requiring a separate static password first.
    #[serde(default)]
    pub lan_pairing_enabled: bool,
}

impl WebAuthConfig {
    pub(crate) fn set_password(store_dir: &Path, password: &str) -> Result<PathBuf, String> {
        let verifier = super::spake2p::create_verifier(password)?;
        let mut cfg = Self::load(store_dir);
        cfg.spake2 = Some(verifier);
        cfg.save(store_dir)
    }

    pub fn path(store_dir: &Path) -> PathBuf {
        store_dir.join("web").join(AUTH_CONFIG_FILE)
    }

    pub fn load(store_dir: &Path) -> Self {
        let p = Self::path(store_dir);
        std::fs::read(&p)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, store_dir: &Path) -> Result<PathBuf, String> {
        let p = Self::path(store_dir);
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| format!("Failed to serialize auth config: {e}"))?;
        write_atomic_private(&p, &bytes)?;
        Ok(p)
    }

    pub fn has_any_auth(&self) -> bool {
        self.spake2.is_some() || self.oidc_configured() || !self.webauthn_creds.is_empty()
    }

    pub fn oidc_configured(&self) -> bool {
        self.oidc.enabled
            && !self.oidc.issuer.trim().is_empty()
            && !self.oidc.client_id.trim().is_empty()
            && (!self.oidc.allowed_subs.is_empty() || !self.oidc.allowed_emails.is_empty())
    }
}

/// Thread-safe handle to `<store_dir>/web/auth_config.json` with atomic persistence.
#[derive(Clone)]
pub struct AuthConfigHandle {
    store_dir: PathBuf,
    inner: Arc<RwLock<WebAuthConfig>>,
}

impl AuthConfigHandle {
    pub fn load(store_dir: &Path) -> Self {
        let cfg = WebAuthConfig::load(store_dir);
        Self {
            store_dir: store_dir.to_path_buf(),
            inner: Arc::new(RwLock::new(cfg)),
        }
    }

    pub fn snapshot(&self) -> WebAuthConfig {
        self.inner.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn update<R>(&self, f: impl FnOnce(&mut WebAuthConfig) -> R) -> Result<R, String> {
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let mut next = guard.clone();
        let out = f(&mut next);
        next.save(&self.store_dir)?;
        *guard = next;
        Ok(out)
    }
}

/// Trust provenance of the certificate currently served by the listener.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TlsProvenance {
    PlainHttp = 0,
    LanCaOrSelfSigned = 1,
    VerifiedAcmeOrManual = 2,
}

impl TlsProvenance {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::LanCaOrSelfSigned,
            2 => Self::VerifiedAcmeOrManual,
            _ => Self::PlainHttp,
        }
    }
}

/// Shared atomic holder for active `TlsProvenance`.
#[derive(Clone)]
pub struct TlsProvenanceCell(Arc<AtomicU8>);

impl TlsProvenanceCell {
    pub fn new(initial: TlsProvenance) -> Self {
        Self(Arc::new(AtomicU8::new(initial as u8)))
    }

    pub fn get(&self) -> TlsProvenance {
        TlsProvenance::from_u8(self.0.load(Ordering::Acquire))
    }

    pub fn set(&self, v: TlsProvenance) {
        self.0.store(v as u8, Ordering::Release);
    }
}

/// Unwrap IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d` -> `IpAddr::V4`).
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    ip.to_canonical()
}

pub fn is_loopback_ip(ip: IpAddr) -> bool {
    canonical_ip(ip).is_loopback()
}

/// True for loopback, RFC 1918 private LAN, IPv4 link-local, IPv6 ULA, and IPv6 link-local.
pub fn is_lan_or_loopback(ip: IpAddr) -> bool {
    match canonical_ip(ip) {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return true;
            }
            let seg0 = v6.segments()[0];
            // fc00::/7 (ULA) and fe80::/10 (link-local).
            (seg0 & 0xfe00) == 0xfc00 || (seg0 & 0xffc0) == 0xfe80
        }
    }
}

/// Fail-closed startup bind gate:
/// - Refuse plain `--http-only` / `--local-http` on any non-loopback address.
/// - Refuse `--proxy-protocol` without at least one `--trusted-proxy` IP.
/// - Refuse proxy listeners (`--proxy-protocol` or `--trusted-proxy`) without configured auth.
/// - Refuse HTTPS on any non-loopback address until a Vault/SPAKE2+ password is set.
pub fn validate_bind_policy(cfg: &ServerConfig, auth_cfg: &WebAuthConfig) -> Result<(), String> {
    if let Some(plain) = cfg.http_only {
        if !is_loopback_ip(plain.ip()) {
            return Err(format!(
                "Refusing unencrypted --http-only on non-loopback address {plain}. Bind 127.0.0.1 / ::1 or use HTTPS."
            ));
        }
    }
    if let Some(local) = cfg.local_http {
        if !is_loopback_ip(local.ip()) {
            return Err(format!(
                "Refusing unencrypted --local-http on non-loopback address {local}. Bind 127.0.0.1 / ::1."
            ));
        }
    }
    if cfg.proxy_protocol && cfg.trusted_proxies.is_empty() {
        return Err("Refusing --proxy-protocol without at least one --trusted-proxy IP.".into());
    }
    let proxy_active = cfg.proxy_protocol
        || !cfg.trusted_proxies.is_empty()
        || cfg.proxy_http.is_some()
        || cfg.proxy_https.is_some();
    if proxy_active && !auth_cfg.has_any_auth() {
        return Err(
            "Refusing proxy mode without authentication configured. Set a password first with 'backmux web password'.".into(),
        );
    }
    let lan_pair_ok = auth_cfg.lan_pairing_enabled && cfg.self_signed;
    if cfg.http_only.is_none()
        && cfg.local_http.is_none()
        && cfg.proxy_http.is_none()
        && cfg.proxy_https.is_none()
    {
        if !is_loopback_ip(cfg.https_addr.ip()) && !auth_cfg.has_any_auth() && !lan_pair_ok {
            return Err(format!(
                "Refusing to bind non-loopback address {} without a password or active device pairing. Set a password with 'backmux web password' or choose Pair device.",
                cfg.https_addr
            ));
        }
    } else if cfg.remote_enabled
        && !is_loopback_ip(cfg.https_addr.ip())
        && !auth_cfg.has_any_auth()
        && !lan_pair_ok
    {
        return Err(format!(
            "Refusing to bind non-loopback address {} without a password. Set one first with 'backmux web password'.",
            cfg.https_addr
        ));
    }
    Ok(())
}

/// Enforce verified TLS for off-LAN (public internet) source IPs.
pub fn check_offlan_tls_gate(
    client_ip: Option<IpAddr>,
    provenance: TlsProvenance,
    via_trusted_proxy: bool,
) -> Result<(), &'static str> {
    let Some(ip) = client_ip else {
        return Ok(());
    };
    if !is_lan_or_loopback(ip)
        && provenance == TlsProvenance::LanCaOrSelfSigned
        && !via_trusted_proxy
    {
        return Err(
            "Off-LAN connections require an ACME short-lived public IP certificate, ACME domain certificate, or user-provided TLS certificate.",
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_loopback_lan_and_public_ips() {
        let parse = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(is_loopback_ip(parse("127.0.0.1")));
        assert!(is_loopback_ip(parse("::1")));
        assert!(is_loopback_ip(parse("::ffff:127.0.0.1")));
        assert!(!is_loopback_ip(parse("192.168.1.5")));

        for lan in [
            "127.0.0.1",
            "::1",
            "10.0.0.4",
            "172.16.5.9",
            "192.168.72.91",
            "169.254.1.2",
            "fd00::42",
            "fe80::1",
            "::ffff:192.168.72.49",
        ] {
            assert!(
                is_lan_or_loopback(parse(lan)),
                "expected LAN/loopback for {lan}"
            );
        }
        for pub_ip in [
            "1.1.1.1",
            "8.8.8.8",
            "203.0.113.5",
            "2001:db8::1",
            "::ffff:203.0.113.5",
        ] {
            assert!(
                !is_lan_or_loopback(parse(pub_ip)),
                "expected off-LAN for {pub_ip}"
            );
        }
    }

    #[test]
    fn bind_policy_and_offlan_gate_fail_closed() {
        let mut cfg = ServerConfig::default();
        let mut auth = WebAuthConfig::default();

        cfg.http_only = Some("0.0.0.0:8787".parse().unwrap());
        assert!(validate_bind_policy(&cfg, &auth).is_err());
        cfg.http_only = Some("127.0.0.1:8787".parse().unwrap());
        assert!(validate_bind_policy(&cfg, &auth).is_ok());

        cfg.http_only = None;
        cfg.https_addr = "0.0.0.0:8443".parse().unwrap();
        assert!(validate_bind_policy(&cfg, &auth).is_err());
        cfg.https_addr = "127.0.0.1:8443".parse().unwrap();
        assert!(validate_bind_policy(&cfg, &auth).is_ok());

        // --proxy-protocol requires --trusted-proxy and configured auth even on loopback.
        cfg.proxy_protocol = true;
        assert!(validate_bind_policy(&cfg, &auth).is_err());
        cfg.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
        assert!(validate_bind_policy(&cfg, &auth).is_err());

        cfg.https_addr = "0.0.0.0:8443".parse().unwrap();
        auth.spake2 = Some(Spake2Verifier {
            salt_hex: "00".repeat(16),
            pbkdf2_iters: DEFAULT_PBKDF2_ITERS,
            w0_hex: "01".repeat(32),
            l_point_hex: "02".repeat(33),
            updated_unix: 1,
        });
        assert!(validate_bind_policy(&cfg, &auth).is_ok());

        let lan: IpAddr = "192.168.72.91".parse().unwrap();
        let pub_ip: IpAddr = "203.0.113.5".parse().unwrap();
        assert!(check_offlan_tls_gate(Some(lan), TlsProvenance::LanCaOrSelfSigned, false).is_ok());
        assert!(
            check_offlan_tls_gate(Some(pub_ip), TlsProvenance::LanCaOrSelfSigned, false).is_err()
        );
        assert!(
            check_offlan_tls_gate(Some(pub_ip), TlsProvenance::LanCaOrSelfSigned, true).is_ok()
        );
        assert!(
            check_offlan_tls_gate(Some(pub_ip), TlsProvenance::VerifiedAcmeOrManual, false).is_ok()
        );
        assert!(check_offlan_tls_gate(Some(pub_ip), TlsProvenance::PlainHttp, false).is_ok());
    }

    #[test]
    fn auth_config_persists_with_0600_mode() {
        let dir = tempfile::tempdir().unwrap();
        let handle = AuthConfigHandle::load(dir.path());
        handle
            .update(|c| {
                c.fido2_mode = Fido2Mode::RequiredWithOauth;
                c.oidc.enabled = true;
                c.oidc.issuer = "https://idp.example".into();
                c.oidc.client_id = "bm".into();
                c.oidc.allowed_subs = vec!["user-1".into()];
            })
            .unwrap();
        let path = WebAuthConfig::path(dir.path());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let reloaded = WebAuthConfig::load(dir.path());
        assert_eq!(reloaded.fido2_mode, Fido2Mode::RequiredWithOauth);
        assert!(reloaded.oidc_configured());
    }
}
