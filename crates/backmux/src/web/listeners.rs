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
        ((direct || args.proxy_https.is_some()) && !args.self_signed && args.tls_cert.is_none()).then_some(args.http_addr);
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
        // Existing listeners are skipped below, so check for collisions among
        // the requested addresses first, including wildcard binds.
        if requested.iter().any(|other| addrs_overlap(addr, *other)) {
            return Err(format!(
                "Two listeners would use port {} on {}.",
                addr.port(),
                addr.ip()
            ));
        }
        requested.push(addr);
        if current.running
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
            .any(|live| addrs_overlap(addr, live))
        {
            continue;
        }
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
        socket.bind(addr).map_err(|e| match e.kind() {
            ErrorKind::PermissionDenied if Some(addr) == http => format!(
                "HTTP-01 listener {} denied. Set Validation port to 8080 and forward public TCP 80 there. LAN access skips validation.",
                addr.port()
            ),
            ErrorKind::PermissionDenied => format!(
                "Permission denied on port {}. Try an available high port such as 8443.",
                addr.port()
            ),
            ErrorKind::AddrInUse if Some(addr) == http => format!(
                "HTTP-01 listener {addr} is already in use. Forward public TCP 80 to a free Validation port."
            ),
            ErrorKind::AddrInUse if Some(addr) == https => format!(
                "HTTPS service {addr} is already in use. Change HTTPS port and update the public mapping."
            ),
            ErrorKind::AddrInUse => {
                format!("Port {} is already in use on {}.", addr.port(), addr.ip())
            }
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
        } else {
            vec![format!("https://{addr}")]
        };
    }
    interfaces
        .iter()
        .filter(|ip| {
            ip.is_ipv4() == addr.is_ipv4() && is_lan_or_loopback(**ip) && !is_loopback_ip(**ip)
        })
        .map(|ip| format!("https://{}", SocketAddr::new(*ip, addr.port())))
        .collect()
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
}
