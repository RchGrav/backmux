//! Check the requested listeners before replacing a running web service.
use super::{
    auth_config::{is_lan_or_loopback, is_loopback_ip, validate_bind_policy, WebAuthConfig},
    server::parse_args,
    state::{WebConfigFile, WebStatusFile},
};
use std::{
    io::ErrorKind,
    net::{IpAddr, SocketAddr},
    path::Path,
};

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
    validate_bind_policy(&args, &WebAuthConfig::load(dir))?;
    let direct = cfg.is_remote_enabled() || (cfg.is_local_enabled() && cfg.lan_addr.is_some());
    let http = (direct && !args.self_signed).then_some(args.http_addr);
    let https = direct.then_some(args.https_addr);
    let mut sockets = Vec::new();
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
        if current.running
            && [current.http_addr.as_ref(), current.https_addr.as_ref()]
                .into_iter()
                .flatten()
                .any(|s| s.parse::<SocketAddr>() == Ok(addr))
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
        socket.bind(addr).map_err(|e| match e.kind() {
            ErrorKind::PermissionDenied if Some(addr) == http => format!(
                "ACME needs HTTP port {}. Permission denied. For LAN, set Remote > Certificate to LAN.",
                addr.port()
            ),
            ErrorKind::PermissionDenied => format!(
                "Permission denied on port {}. Try an available high port such as 8443.",
                addr.port()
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
    if let Some(bind) = status.https_addr.as_deref() {
        println!("https_bind={bind}");
        for url in lan_urls(status, &super::lan_ca::local_interface_ips(true)) {
            println!("lan_url={url}");
        }
    }
}
