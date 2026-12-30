//! Check the requested listeners before replacing a running web service.
use super::{
    auth_config::{is_lan_or_loopback, is_loopback_ip, validate_bind_policy, WebAuthConfig},
    server::{parse_args, ServerConfig},
    state::{WebConfigFile, WebStatusFile},
};
use std::{
    io::ErrorKind,
    net::{IpAddr, SocketAddr},
    path::Path,
};

fn addrs_overlap(a: SocketAddr, b: SocketAddr) -> bool {
    a.port() != 0
        && a.port() == b.port()
        && a.is_ipv4() == b.is_ipv4()
        && (a.ip() == b.ip() || a.ip().is_unspecified() || b.ip().is_unspecified())
}

pub(crate) fn check(
    dir: &Path,
    cfg: &WebConfigFile,
    current: &WebStatusFile,
) -> Result<(), String> {
    cfg.validate()?;
    if !cfg.is_local_enabled() && !cfg.is_remote_enabled() && !cfg.is_proxy_enabled() {
        return Err("Enable a listener before starting the server.".into());
    }
    let args = parse_args(&cfg.to_cli_args(None))?;
    super::access::preflight(cfg, &args)?;
    validate_bind_policy(&args, &WebAuthConfig::load(dir))?;
    let direct = cfg.is_remote_enabled() || (cfg.is_local_enabled() && cfg.lan_addr.is_some());
    let http =
        ((direct || args.proxy_https.is_some()) && !args.self_signed && args.tls_cert.is_none())
            .then_some(args.http_addr);
    let https = direct.then_some(args.https_addr);
    let mut sockets = Vec::new();
    let mut requested = Vec::<SocketAddr>::new();
    for addr in [
        args.http_only,
        args.local_http,
        args.proxy_http,
        args.proxy_https,
        https,
        http,
    ]
    .into_iter()
    .flatten()
    {
        // Existing listener ports are probed on ephemeral ports below, so
        // check requested collisions first, including wildcard binds.
        if requested.iter().any(|other| addrs_overlap(addr, *other)) {
            return Err(format!(
                "Two listeners would use port {} on {}.",
                addr.port(),
                addr.ip()
            ));
        }
        requested.push(addr);
        let overlaps_current = current.running
            && [
                current.local_http_addr.as_ref(),
                current.proxy_http_addr.as_ref(),
                current.proxy_https_addr.as_ref(),
                current.http_addr.as_ref(),
                current.https_addr.as_ref(),
            ]
            .into_iter()
            .flatten()
            .filter_map(|s| s.parse::<SocketAddr>().ok())
            .any(|live| addrs_overlap(addr, live));
        // Probe the interface on an ephemeral port when the old listener owns
        // this port; a wildcard old bind must not hide an unavailable new IP.
        let probe = if overlaps_current {
            SocketAddr::new(addr.ip(), 0)
        } else {
            addr
        };
        // Bind without listening. The actual bind is still authoritative if
        // another process claims the port between this check and startup.
        let socket = if addr.is_ipv4() {
            tokio::net::TcpSocket::new_v4()
        } else {
            tokio::net::TcpSocket::new_v6()
        }
        .map_err(|e| e.to_string())?;
        // Match Tokio's Unix listener. Closed client connections can linger
        // in TIME_WAIT after the previous service has released its listener.
        socket.set_reuseaddr(true).map_err(|e| e.to_string())?;
        socket.bind(probe).map_err(|e| match e.kind() {
            ErrorKind::PermissionDenied if Some(addr) == http => format!(
                "HTTP-01 listener {} denied ({e}). Set Validation port to 8080 and forward public TCP 80 there. LAN access skips validation.",
                addr.port()
            ),
            ErrorKind::PermissionDenied => format!(
                "Permission denied on port {} ({e}). Try an available high port such as 8443.",
                addr.port()
            ),
            ErrorKind::AddrInUse if Some(addr) == http => format!(
                "HTTP-01 listener {addr} is already in use. Forward public TCP 80 to a free Validation port."
            ),
            ErrorKind::AddrInUse if Some(addr) == https => format!(
                "HTTPS service {addr} is already in use. Change HTTPS port and update the public mapping."
            ),
            ErrorKind::AddrInUse => {
                let owners = super::port_diag::find_same_uid_port_owners(addr.port());
                if let Some(o) = owners.first() {
                    format!(
                        "Port {} is already in use on {} (held by '{}' PID {}, {}): {e}.",
                        addr.port(),
                        addr.ip(),
                        o.comm,
                        o.pid,
                        o.addr
                    )
                } else {
                    format!("Port {} is already in use on {}: {e}.", addr.port(), addr.ip())
                }
            }
            ErrorKind::AddrNotAvailable => format!(
                "Address {} is not assigned to any active network interface on this host ({e}). Use 0.0.0.0, 127.0.0.1, or an assigned NIC IP.",
                addr.ip()
            ),
            _ => format!("Cannot bind {addr}. {e}"),
        })?;
        sockets.push(socket);
    }
    Ok(())
}

pub(super) fn public_url(cfg: &ServerConfig, bound_port: u16) -> Option<String> {
    let host = cfg.domains.first().cloned().or_else(|| {
        cfg.public_ip.map(|ip| match ip {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        })
    })?;
    match cfg.external_https_port.unwrap_or(bound_port) {
        443 => Some(format!("https://{host}")),
        port => Some(format!("https://{host}:{port}")),
    }
}
pub(crate) fn lan_urls(status: &WebStatusFile, interfaces: &[IpAddr]) -> Vec<String> {
    let Some(addr) = status
        .https_addr
        .as_deref()
        .filter(|_| status.running)
        .and_then(|s| s.parse::<SocketAddr>().ok())
    else {
        return Vec::new();
    };
    if !addr.ip().is_unspecified() {
        return if is_loopback_ip(addr.ip()) {
            Vec::new()
        } else if interfaces.contains(&addr.ip()) {
            vec![format!("https://{addr}")]
        } else {
            Vec::new()
        };
    }
    let mut urls: Vec<String> = interfaces
        .iter()
        .filter(|ip| {
            ip.is_ipv4() == addr.is_ipv4()
                && is_lan_or_loopback(**ip)
                && !is_loopback_ip(**ip)
                // A link-local IPv6 URL needs an interface scope unavailable here.
                && !matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local())
        })
        .map(|ip| format!("https://{}", SocketAddr::new(*ip, addr.port())))
        .collect();
    let mut seen = std::collections::HashSet::new();
    urls.retain(|url| seen.insert(url.clone()));
    urls
}

/// Truthful summary separating bound sockets from client-usable URLs (`#84` / `A2`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UsableUrls {
    pub active_binds: Vec<String>,
    pub local_connect_url: Option<String>,
    pub lan_connect_urls: Vec<String>,
    pub forwarded_or_public_url: Option<String>,
    pub missing_url_reason: Option<String>,
}

pub fn compute_usable_urls(
    status: &WebStatusFile,
    _cfg: &WebConfigFile,
    interfaces: &[IpAddr],
) -> UsableUrls {
    if !status.running {
        return UsableUrls::default();
    }
    let mut out = UsableUrls::default();
    for b in [
        status.https_addr.as_deref().map(|a| format!("HTTPS {a}")),
        status
            .local_http_addr
            .as_deref()
            .or(status.http_addr.as_deref().filter(|_| !status.tls))
            .map(|a| format!("HTTP {a}")),
        status
            .http_addr
            .as_deref()
            .filter(|_| {
                status.tls && status.local_http_addr.as_deref() != status.http_addr.as_deref()
            })
            .map(|a| format!("HTTP-01 {a}")),
        status
            .proxy_https_addr
            .as_deref()
            .map(|a| format!("Proxy-HTTPS {a}")),
        status
            .proxy_http_addr
            .as_deref()
            .map(|a| format!("Proxy-HTTP {a}")),
    ]
    .into_iter()
    .flatten()
    {
        if !out.active_binds.contains(&b) {
            out.active_binds.push(b);
        }
    }

    let loopback_url_for = |scheme: &str, raw: &str| -> Option<String> {
        let sa = raw.parse::<SocketAddr>().ok()?;
        let host = if sa.ip().is_unspecified() {
            if sa.is_ipv6() {
                "[::1]".into()
            } else {
                "127.0.0.1".into()
            }
        } else if is_loopback_ip(sa.ip()) {
            if sa.is_ipv6() {
                format!("[{}]", sa.ip())
            } else {
                sa.ip().to_string()
            }
        } else {
            return None;
        };
        Some(format!("{scheme}://{host}:{}", sa.port()))
    };

    out.local_connect_url = status
        .local_http_addr
        .as_deref()
        .and_then(|a| loopback_url_for("http", a))
        .or_else(|| {
            status
                .http_addr
                .as_deref()
                .filter(|_| !status.tls)
                .and_then(|a| loopback_url_for("http", a))
        })
        .or_else(|| {
            status
                .https_addr
                .as_deref()
                .and_then(|a| loopback_url_for("https", a))
        })
        .or_else(|| {
            status
                .https_addr
                .as_deref()
                .and_then(|a| a.parse::<SocketAddr>().ok())
                .map(|sa| format!("https://{sa}"))
        });

    out.lan_connect_urls = lan_urls(status, interfaces);
    out.forwarded_or_public_url = status.public_url.clone();

    if let Some(sa) = status
        .https_addr
        .as_deref()
        .and_then(|a| a.parse::<SocketAddr>().ok())
    {
        if !is_loopback_ip(sa.ip())
            && out.lan_connect_urls.is_empty()
            && out.forwarded_or_public_url.is_none()
        {
            out.missing_url_reason = Some(format!(
                "Listening on {sa}, but no active non-loopback LAN {} address matches this listener on this host.",
                if sa.is_ipv6() { "IPv6" } else { "IPv4" }
            ));
        }
    } else if (status.proxy_http_addr.is_some() || status.proxy_https_addr.is_some())
        && out.local_connect_url.is_none()
        && out.forwarded_or_public_url.is_none()
    {
        out.missing_url_reason = Some(
            "Proxy listener is active; client URL is served by your upstream reverse proxy.".into(),
        );
    } else if out.active_binds.is_empty() {
        out.missing_url_reason =
            Some("Server has not published any bound listener addresses.".into());
    }
    out
}

pub(crate) fn print_active(status: &WebStatusFile) {
    if let Some(execution) = &status.execution {
        println!("service_id={}", execution.process.id());
    } else {
        println!("managed=false");
    }
    if let Some(bind) = status.https_addr.as_deref() {
        println!("https_bind={bind}");
        for url in lan_urls(status, &super::lan_ca::local_interface_ips(true)) {
            println!("lan_url={url}");
        }
    }
}
pub(super) fn write_status_file(
    path: Option<&std::path::Path>,
    http_addr: Option<SocketAddr>,
    https_addr: Option<SocketAddr>,
    tls: bool,
) {
    let Some(path) = path else { return };
    let val = serde_json::json!({
        "http_addr": http_addr.map(|a| a.to_string()),
        "https_addr": https_addr.map(|a| a.to_string()),
        "tls": tls,
        "pid": std::process::id(),
    });
    let _ = super::acme::write_atomic_private(path, val.to_string().as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn restart_allows_switching_between_wildcard_and_specific_ip_on_same_port() {
        let dir = tempfile::tempdir().unwrap();
        WebAuthConfig::set_password(dir.path(), "test-password-1234").unwrap();

        // Live listener on 0.0.0.0:P -> switching to 127.0.0.1:P on restart must pass.
        let wild_listener = TcpListener::bind("0.0.0.0:0").unwrap();
        let port = wild_listener.local_addr().unwrap().port();
        let live_wild = WebStatusFile {
            running: true,
            https_addr: Some(format!("0.0.0.0:{port}")),
            ..Default::default()
        };
        let to_specific = WebConfigFile {
            http_only_addr: format!("127.0.0.1:{port}"),
            ..Default::default()
        };
        check(dir.path(), &to_specific, &live_wild).unwrap();
        drop(wild_listener);

        // Live listener on 127.0.0.1:P2 -> switching to 0.0.0.0:P2 on restart must pass.
        let spec_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port2 = spec_listener.local_addr().unwrap().port();
        let live_spec = WebStatusFile {
            running: true,
            http_addr: Some(format!("127.0.0.1:{port2}")),
            ..Default::default()
        };
        let to_wild = WebConfigFile {
            lan_addr: Some(format!("0.0.0.0:{port2}").parse().unwrap()),
            ..Default::default()
        };
        check(dir.path(), &to_wild, &live_spec).unwrap();

        // Unrelated port occupied by another listener still fails preflight.
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let other_port = other.local_addr().unwrap().port();
        let conflict = WebConfigFile {
            http_only_addr: format!("127.0.0.1:{other_port}"),
            ..Default::default()
        };
        let err = check(dir.path(), &conflict, &live_spec).unwrap_err();
        assert!(err.contains("already in use"), "unexpected error: {err}");
    }

    #[test]
    fn unavailable_interface_is_rejected_even_when_replacing_a_wildcard() {
        let dir = tempfile::tempdir().unwrap();
        WebAuthConfig::set_password(dir.path(), "test-password-1234").unwrap();
        let cfg = WebConfigFile {
            lan_addr: Some("192.0.2.222:8443".parse().unwrap()),
            ..Default::default()
        };
        let current = WebStatusFile {
            running: true,
            https_addr: Some("0.0.0.0:8443".into()),
            ..Default::default()
        };
        let err = check(dir.path(), &cfg, &current).unwrap_err();
        assert!(err.contains("not assigned"), "{err}");
    }

    #[test]
    fn usable_urls_drop_removed_interface_duplicates_and_unscoped_ipv6() {
        let mut status = WebStatusFile {
            running: true,
            https_addr: Some("192.168.1.25:8443".into()),
            ..Default::default()
        };
        let cfg = WebConfigFile::default();
        let urls = compute_usable_urls(&status, &cfg, &[]);
        assert!(urls.lan_connect_urls.is_empty());
        assert!(urls.missing_url_reason.is_some());
        status.https_addr = Some("[::]:8443".into());
        let interfaces = ["fe80::1", "fd00::1", "fd00::2", "fd00::1"].map(|ip| ip.parse().unwrap());
        assert_eq!(
            lan_urls(&status, &interfaces),
            ["https://[fd00::1]:8443", "https://[fd00::2]:8443"]
        );
        status.https_addr = None;
        assert!(compute_usable_urls(&status, &cfg, &[])
            .missing_url_reason
            .is_some());
    }

    #[test]
    fn usable_urls_distinguishes_bound_wildcard_multi_nic_dhcp_change_and_no_lan() {
        let cfg = WebConfigFile::default();
        let st = WebStatusFile {
            running: true,
            tls: true,
            https_addr: Some("0.0.0.0:8443".into()),
            public_url: Some("https://forwarded.example:9443".into()),
            ..Default::default()
        };
        let nics_before: Vec<IpAddr> = vec![
            "192.168.1.25".parse().unwrap(),
            "10.0.0.42".parse().unwrap(),
        ];
        let u1 = compute_usable_urls(&st, &cfg, &nics_before);
        assert_eq!(u1.active_binds, vec!["HTTPS 0.0.0.0:8443"]);
        assert_eq!(
            u1.local_connect_url.as_deref(),
            Some("https://127.0.0.1:8443")
        );
        assert_eq!(
            u1.lan_connect_urls,
            vec!["https://192.168.1.25:8443", "https://10.0.0.42:8443"]
        );
        assert_eq!(
            u1.forwarded_or_public_url.as_deref(),
            Some("https://forwarded.example:9443")
        );
        assert!(u1.missing_url_reason.is_none());

        // Simulate DHCP address change on active interface -> usable URLs update immediately.
        let nics_after: Vec<IpAddr> = vec!["192.168.1.99".parse().unwrap()];
        let u2 = compute_usable_urls(&st, &cfg, &nics_after);
        assert_eq!(u2.lan_connect_urls, vec!["https://192.168.1.99:8443"]);

        // Zero active non-loopback LAN NICs without public URL -> explicit explanation.
        let st_no_pub = WebStatusFile {
            public_url: None,
            ..st
        };
        let u3 = compute_usable_urls(&st_no_pub, &cfg, &[]);
        assert!(u3.lan_connect_urls.is_empty());
        assert!(u3
            .missing_url_reason
            .as_deref()
            .unwrap()
            .contains("no active non-loopback LAN"));
    }
}
