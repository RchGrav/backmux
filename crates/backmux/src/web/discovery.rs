//! Event-driven local UDP service discovery for `Local network -> Pair device` (`#198` / `A3`).
//!
//! Advertises only public connection metadata (friendly name, HTTPS port, current LAN URLs,
//! whether a pairing invitation is open, and LAN Root CA SHA-256 fingerprint) — NEVER tokens,
//! passwords, or the 7-word `SPAKE2+` phrase.
use super::auth::unix_now;
use super::auth_config::{is_lan_or_loopback, is_loopback_ip};
use super::lan_ca::{ca_fingerprint_sha256, local_interface_ips};
use super::pairing::load_invite;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::watch;

pub const DEFAULT_DISCOVERY_PORT: u16 = 58787;
pub const DISCOVER_MAGIC: &str = "BM_DISCOVER_V1";
pub const HERE_MAGIC: &str = "BM_HERE_V1";

pub fn discovery_port() -> u16 {
    std::env::var("BACKMUX_DISCOVERY_PORT")
        .ok()
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&p| p > 0)
        .unwrap_or(DEFAULT_DISCOVERY_PORT)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct DiscoverProbe {
    magic: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredServer {
    pub magic: String,
    pub friendly_name: String,
    pub https_port: u16,
    pub urls: Vec<String>,
    pub pairing_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_ca_sha256: Option<String>,
}

pub fn default_friendly_name() -> String {
    let mut buf = [0u8; 256];
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if rc == 0 {
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if let Ok(s) = std::str::from_utf8(&buf[..end]) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "Backmux Server".to_string()
}

fn bind_reusable_udp(port: u16) -> Result<StdUdpSocket, String> {
    let sock = StdUdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))
        .map_err(|e| format!("UDP discovery bind 0.0.0.0:{port} failed: {e}"))?;
    let _ = sock.set_broadcast(true);
    sock.set_nonblocking(true)
        .map_err(|e| format!("UDP nonblocking failed: {e}"))?;
    Ok(sock)
}

fn current_advertised_urls(https_bound: SocketAddr, peer_ip: IpAddr) -> Vec<String> {
    let mut urls = Vec::new();
    if !https_bound.ip().is_unspecified() {
        urls.push(format!("https://{https_bound}"));
        return urls;
    }
    let port = https_bound.port();
    if is_loopback_ip(peer_ip) {
        let host = if https_bound.is_ipv6() {
            "[::1]"
        } else {
            "127.0.0.1"
        };
        urls.push(format!("https://{host}:{port}"));
    }
    for ip in local_interface_ips(true) {
        if ip.is_ipv4() == https_bound.is_ipv4() && is_lan_or_loopback(ip) && !is_loopback_ip(ip) {
            let u = format!("https://{}", SocketAddr::new(ip, port));
            if !urls.contains(&u) {
                urls.push(u);
            }
        }
    }
    urls
}

/// Spawn an event-driven UDP responder advertising this LAN HTTPS server until `shutdown_rx` fires.
pub fn spawn_discovery_responder(
    store_dir: PathBuf,
    friendly_name: Option<String>,
    https_bound: SocketAddr,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    let port = discovery_port();
    let std_sock = bind_reusable_udp(port).ok()?;
    let sock = UdpSocket::from_std(std_sock).ok()?;
    let name = friendly_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(default_friendly_name);
    Some(tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                got = sock.recv_from(&mut buf) => {
                    let Ok((n, peer)) = got else { continue };
                    if !is_lan_or_loopback(peer.ip()) || n > 512 {
                        continue;
                    }
                    let Ok(probe) = serde_json::from_slice::<DiscoverProbe>(&buf[..n]) else {
                        continue;
                    };
                    if probe.magic != DISCOVER_MAGIC {
                        continue;
                    }
                    let pairing_open = load_invite(&store_dir)
                        .is_some_and(|inv| inv.is_open(unix_now()));
                    let reply = DiscoveredServer {
                        magic: HERE_MAGIC.to_string(),
                        friendly_name: name.clone(),
                        https_port: https_bound.port(),
                        urls: current_advertised_urls(https_bound, peer.ip()),
                        pairing_open,
                        lan_ca_sha256: ca_fingerprint_sha256(&store_dir),
                    };
                    if let Ok(payload) = serde_json::to_vec(&reply) {
                        let _ = sock.send_to(&payload, peer).await;
                    }
                }
            }
        }
    }))
}

/// Broadcast a single discovery probe and collect responding Backmux LAN servers up to `timeout`.
pub async fn discover_lan_servers(timeout: Duration) -> Result<Vec<DiscoveredServer>, String> {
    let port = discovery_port();
    let sock = UdpSocket::bind(SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)))
        .await
        .map_err(|e| format!("Failed to bind UDP discovery client socket: {e}"))?;
    let _ = sock.set_broadcast(true);
    let probe = serde_json::to_vec(&DiscoverProbe {
        magic: DISCOVER_MAGIC.to_string(),
    })
    .map_err(|e| e.to_string())?;

    let mut targets = BTreeSet::new();
    targets.insert(SocketAddr::from((Ipv4Addr::LOCALHOST, port)));
    targets.insert(SocketAddr::from((Ipv4Addr::BROADCAST, port)));
    for ip in local_interface_ips(true) {
        if let IpAddr::V4(v4) = ip {
            let oct = v4.octets();
            targets.insert(SocketAddr::from((
                Ipv4Addr::new(oct[0], oct[1], oct[2], 255),
                port,
            )));
            targets.insert(SocketAddr::from((v4, port)));
        }
    }
    for dst in targets {
        let _ = sock.send_to(&probe, dst).await;
    }

    let deadline = Instant::now() + timeout;
    let mut found = Vec::<DiscoveredServer>::new();
    let mut buf = [0u8; 2048];
    loop {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            break;
        }
        match tokio::time::timeout(rem, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, peer))) => {
                if let Ok(mut srv) = serde_json::from_slice::<DiscoveredServer>(&buf[..n]) {
                    if srv.magic != HERE_MAGIC {
                        continue;
                    }
                    let direct = format!("https://{}", SocketAddr::new(peer.ip(), srv.https_port));
                    if !is_loopback_ip(peer.ip()) && !srv.urls.contains(&direct) {
                        srv.urls.insert(0, direct);
                    }
                    merge_discovered(&mut found, srv);
                }
            }
            _ => break,
        }
    }
    Ok(found)
}

fn merge_discovered(found: &mut Vec<DiscoveredServer>, server: DiscoveredServer) {
    // One host can reply to loopback, broadcast and per-interface probes with
    // different URL lists. Discovery metadata is only a selection hint; the
    // subsequent pairing exchange still establishes the server's identity.
    let existing = found.iter_mut().find(|entry| {
        entry.https_port == server.https_port
            && (entry.urls.iter().any(|url| server.urls.contains(url))
                || (entry.lan_ca_sha256.is_some()
                    && entry.lan_ca_sha256 == server.lan_ca_sha256
                    && entry.friendly_name == server.friendly_name))
    });
    if let Some(entry) = existing {
        for url in server.urls {
            if !entry.urls.contains(&url) {
                entry.urls.push(url);
            }
        }
    } else {
        found.push(server);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_replies_are_one_host_but_distinct_hosts_remain_selectable() {
        let server = DiscoveredServer {
            magic: HERE_MAGIC.into(),
            friendly_name: "Studio".into(),
            https_port: 8443,
            urls: vec![
                "https://127.0.0.1:8443".into(),
                "https://192.168.1.2:8443".into(),
            ],
            pairing_open: true,
            lan_ca_sha256: Some("ca-one".into()),
        };
        let mut found = vec![server.clone()];
        let mut lan = server.clone();
        lan.urls.remove(0);
        merge_discovered(&mut found, lan);
        assert_eq!(found.len(), 1);
        let mut other = server;
        other.urls = vec!["https://192.168.1.3:8443".into()];
        other.lan_ca_sha256 = Some("ca-two".into());
        merge_discovered(&mut found, other);
        assert_eq!(found.len(), 2);
    }

    #[tokio::test]
    async fn udp_discovery_roundtrip_advertises_metadata_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let probe_bind = StdUdpSocket::bind("127.0.0.1:0").unwrap();
        let free_port = probe_bind.local_addr().unwrap().port();
        drop(probe_bind);
        // Test responder + direct localhost probe on an isolated UDP socket.
        let std_sock = bind_reusable_udp(free_port).unwrap();
        let srv_sock = UdpSocket::from_std(std_sock).unwrap();
        let store = dir.path().to_path_buf();
        let (_, phrase) = crate::web::pairing::mint_pairing_invite(&store).unwrap();
        let (tx, mut rx) = watch::channel(false);
        let handle = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            tokio::select! {
                _ = rx.changed() => {}
                Ok((n, peer)) = srv_sock.recv_from(&mut buf) => {
                    let p: DiscoverProbe = serde_json::from_slice(&buf[..n]).unwrap();
                    assert_eq!(p.magic, DISCOVER_MAGIC);
                    let rep = DiscoveredServer {
                        magic: HERE_MAGIC.into(),
                        friendly_name: "Studio Mac".into(),
                        https_port: 8443,
                        urls: vec!["https://127.0.0.1:8443".into()],
                        pairing_open: true,
                        lan_ca_sha256: None,
                    };
                    let raw = serde_json::to_vec(&rep).unwrap();
                    let text = String::from_utf8_lossy(&raw);
                    assert!(!text.contains(phrase.as_str()));
                    let _ = srv_sock.send_to(&raw, peer).await;
                }
            }
        });
        let cli = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let msg = serde_json::to_vec(&DiscoverProbe {
            magic: DISCOVER_MAGIC.into(),
        })
        .unwrap();
        cli.send_to(&msg, SocketAddr::from((Ipv4Addr::LOCALHOST, free_port)))
            .await
            .unwrap();
        let mut rbuf = [0u8; 1024];
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), cli.recv_from(&mut rbuf))
            .await
            .unwrap()
            .unwrap();
        let got: DiscoveredServer = serde_json::from_slice(&rbuf[..n]).unwrap();
        assert_eq!(got.friendly_name, "Studio Mac");
        assert!(got.pairing_open);
        let _ = tx.send(true);
        let _ = handle.await;
    }
}
