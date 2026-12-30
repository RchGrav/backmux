//! Public listener preflight. A successful local bind says nothing about the router.
use super::{
    server::ServerConfig,
    state::{WebConfigFile, WebStatusFile},
    tls_resolver::LoadedCert,
};
use std::net::IpAddr;

fn routable(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            !v.is_private()
                && !v.is_documentation()
                && !v.is_loopback()
                && !v.is_link_local()
                && !matches!(
                    v.octets(),
                    [0 | 224..=255, ..]
                        | [100, 64..=127, ..]
                        | [192, 0, 0, ..]
                        | [192, 88, 99, _]
                        | [198, 18 | 19, ..]
                )
        }
        IpAddr::V6(v) => {
            matches!(v.segments(), [0x2000..=0x3fff, ..])
                && !matches!(
                    v.segments(),
                    [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..]
                )
        }
    }
}

fn fqdn(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.rsplit('.')
            .next()
            .is_some_and(|t| t.bytes().any(|b| b.is_ascii_alphabetic()))
        && s.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(crate) fn preflight(cfg: &WebConfigFile, args: &ServerConfig) -> Result<(), String> {
    if !cfg.is_remote_enabled() && !(cfg.is_proxy_enabled() && cfg.proxy_tls) {
        return Ok(());
    }
    match (&args.tls_cert, &args.tls_key) {
        (Some(c), Some(k)) => {
            if !c.is_absolute() || !k.is_absolute() {
                return Err("Use absolute paths for both PEM files in Advanced.".into());
            }
            let read = |p: &std::path::Path| {
                std::fs::read(p).map_err(|e| format!("Cannot read {}. {e}", p.display()))
            };
            super::tls_resolver::load_certified_key_from_pem(&read(c)?, &read(k)?)?;
            return Ok(());
        }
        (None, None) => (),
        _ => {
            return Err(
                "Set both PEM paths in Advanced or clear both to use automatic certificates."
                    .into(),
            )
        }
    }
    if args.self_signed || cfg.acme_directory.is_some() {
        return Ok(());
    }
    if args.domains.is_empty() && (args.public_ip.is_none() || args.no_ip_cert) {
        return Err("Remote ACME needs a domain or public IP with IP Cert on. For LAN only select Local > LAN access.".into());
    }
    if args.domains.iter().any(|d| !fqdn(d)) {
        return Err("Enter a full DNS name without scheme, wildcard, port or path. Use Public IP for an address.".into());
    }
    if !args.no_ip_cert && args.public_ip.is_some_and(|ip| !routable(ip)) {
        return Err("IP certificates need a publicly routable address. For private addresses choose LAN access.".into());
    }
    let port = args.external_https_port.unwrap_or(args.https_addr.port());
    if port == 80 || port == 0 {
        return Err("Reserve public TCP 80 for HTTP-01. Choose another Public HTTPS port.".into());
    }
    Ok(())
}

/// Keep the previous resolver entry and cache on an invalid renewal.
pub(super) fn verify_order(
    cert: LoadedCert,
    slot: &str,
    cfg: &super::acme::AcmeConfig,
) -> Result<LoadedCert, String> {
    let matches = if slot == "ip" {
        cfg.public_ip.is_some_and(|ip| cert.ip_addrs.contains(&ip))
    } else {
        cfg.domains.iter().all(|d| {
            cert.dns_names
                .contains(&super::tls_resolver::DynamicCertResolver::normalize_sni(d))
        })
    };
    if !matches || !cert.is_valid_at(std::time::SystemTime::now()) {
        return Err(
            "Issued certificate is expired or does not cover the requested identity.".into(),
        );
    }
    Ok(cert)
}

pub(super) fn manual_status(st: &mut WebStatusFile, cert: &LoadedCert) {
    for (slot, names) in [
        (
            &mut st.ip_cert,
            cert.ip_addrs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
        ),
        (&mut st.fqdn_cert, cert.dns_names.clone()),
    ] {
        slot.enabled = !names.is_empty();
        slot.subjects = names;
        slot.not_after_unix = Some(cert.not_after_unix);
        slot.last_result = Some("manual".into());
    }
}

pub(super) fn print_status(st: &WebStatusFile, oidc: bool) {
    if st.uses_lan_ca || !st.tls {
        return;
    }
    if let Some(url) = &st.public_url {
        let clean: String = url.chars().filter(|c| !c.is_control()).collect();
        println!("public_url={clean}");
        if oidc {
            println!("desktop_sign_in={clean}/api/auth/oauth/start");
            println!("oidc_callback={clean}/api/auth/oauth/callback");
        }
    }
    if let Some(addr) = &st.http_addr {
        println!(
            "http01_public_port=80 http01_bind={addr} acme_production={}",
            st.acme_production
        );
    }
    for (name, slot) in [("ip", &st.ip_cert), ("fqdn", &st.fqdn_cert)] {
        if slot.enabled {
            let subjects = if slot.not_after_unix.is_some() {
                slot.subjects.as_slice()
            } else {
                &[]
            };
            println!(
                "{name}_cert={}",
                serde_json::json!({"subjects":subjects,"expires_unix":slot.not_after_unix,"next_check_unix":slot.next_check_unix,"result":slot.last_result,"last_error":slot.last_error})
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets() {
        for ip in [
            "127.0.0.1",
            "0.0.0.0",
            "192.0.2.1",
            "100.64.1.1",
            "198.18.0.1",
            "::ffff:127.0.0.1",
            "fc00::1",
            "2001:db8::1",
        ] {
            assert!(!routable(ip.parse().unwrap()))
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(routable(ip.parse().unwrap()))
        }
        for name in [
            "*.site.org",
            "https://site.org",
            "a.local:443",
            "127.0.0.1",
            "-x.org",
            "x..org",
        ] {
            assert!(!fqdn(name))
        }
        assert!(fqdn("console.example.org"));
    }
    #[test]
    fn mapped_service_and_validation() {
        let mut cfg = WebConfigFile {
            remote_enabled: Some(true),
            domains: vec!["gui.example.org".into()],
            http_addr: "0.0.0.0:8080".into(),
            https_addr: "0.0.0.0:8443".into(),
            external_https_port: Some(9443),
            ..Default::default()
        };
        let parse =
            |cfg: &WebConfigFile| super::super::server::parse_args(&cfg.to_cli_args(None)).unwrap();
        let args = parse(&cfg);
        assert!(preflight(&cfg, &args).is_ok());
        assert_eq!(
            super::super::listeners::public_url(&args, 8443).unwrap(),
            "https://gui.example.org:9443"
        );
        assert_eq!(args.http_addr.port(), 8080);
        cfg.tls_cert = Some("/example.pem".into());
        assert!(preflight(&cfg, &parse(&cfg))
            .unwrap_err()
            .contains("both PEM"));
        cfg.tls_cert = None;
        cfg.domains.clear();
        assert!(preflight(&cfg, &parse(&cfg)).is_err());
        cfg.public_ip = Some("1.1.1.1".into());
        assert!(preflight(&cfg, &parse(&cfg)).is_ok());
        cfg.no_ip_cert = true;
        assert!(preflight(&cfg, &parse(&cfg)).is_err());
        cfg.remote_enabled = Some(false);
        assert!(preflight(&cfg, &parse(&cfg)).is_ok());
    }
}
