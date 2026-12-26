//! Optional HAProxy PROXY protocol v1 and v2 parser for TCP passthrough topologies,
//! plus fail-closed right-to-left `X-Forwarded-For` resolution and listener provenance.
use super::auth_config::canonical_ip;
use axum::http::HeaderMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::io::{AsyncRead, AsyncReadExt};

const V2_SIGNATURE: &[u8; 12] = b"\r\n\r\n\x00\r\nQUIT\n";
const MAX_V1_LEN: usize = 108;

/// Verified source IP metadata attached to incoming HTTP/WebSocket requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClientAddr(pub SocketAddr);

/// Per-request listener provenance attached by `server_loops` before routing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequestProvenance {
    pub peer_ip: IpAddr,
    pub client_ip: IpAddr,
    pub listener_is_loopback: bool,
    pub proxy_enabled: bool,
}

/// True when `peer_ip` matches any explicitly authorized proxy IP (canonicalized).
pub fn is_trusted_proxy(peer_ip: IpAddr, trusted_proxies: &[IpAddr]) -> bool {
    let canon = canonical_ip(peer_ip);
    trusted_proxies.iter().any(|p| canonical_ip(*p) == canon)
}

/// Read a PROXY protocol v1 or v2 header from a freshly accepted TCP stream.
/// Returns the original `peer` address on `LOCAL` / `UNKNOWN` headers.
pub async fn read_proxy_protocol<S: AsyncRead + Unpin>(
    stream: &mut S,
    peer: SocketAddr,
) -> io::Result<SocketAddr> {
    let mut prefix = [0u8; 12];
    stream.read_exact(&mut prefix).await?;
    if &prefix == V2_SIGNATURE {
        return read_v2(stream, peer).await;
    }
    if prefix.starts_with(b"PROXY ") {
        return read_v1(stream, &prefix, peer).await;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "Expected HAProxy PROXY protocol v1 or v2 header.",
    ))
}

async fn read_v1<S: AsyncRead + Unpin>(
    stream: &mut S,
    initial: &[u8],
    peer: SocketAddr,
) -> io::Result<SocketAddr> {
    let mut buf = initial.to_vec();
    while !buf.ends_with(b"\r\n") {
        if buf.len() >= MAX_V1_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "PROXY v1 header exceeds 108 bytes.",
            ));
        }
        let mut byte = [0u8; 1];
        stream.read_exact(&mut byte).await?;
        buf.push(byte[0]);
    }
    let line = std::str::from_utf8(&buf[..buf.len() - 2])
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid UTF-8 in PROXY v1."))?;
    parse_v1_line(line, peer)
}

fn parse_v1_line(line: &str, peer: SocketAddr) -> io::Result<SocketAddr> {
    let parts: Vec<&str> = line.split(' ').collect();
    if parts.len() < 2 || parts[0] != "PROXY" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Malformed PROXY v1 header.",
        ));
    }
    if parts[1] == "UNKNOWN" {
        return Ok(peer);
    }
    if parts.len() != 6 || !matches!(parts[1], "TCP4" | "TCP6") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported PROXY v1 protocol.",
        ));
    }
    let src_ip: IpAddr = parts[2]
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid PROXY v1 source IP."))?;
    let src_port: u16 = parts[4]
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "Invalid PROXY v1 port."))?;
    Ok(SocketAddr::new(canonical_ip(src_ip), src_port))
}

async fn read_v2<S: AsyncRead + Unpin>(
    stream: &mut S,
    peer: SocketAddr,
) -> io::Result<SocketAddr> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await?;
    let ver_cmd = header[0];
    let fam_proto = header[1];
    let len = u16::from_be_bytes([header[2], header[3]]) as usize;
    if (ver_cmd >> 4) != 2 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported PROXY protocol v2 version.",
        ));
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).await?;
    if (ver_cmd & 0x0f) == 0 {
        return Ok(peer); // LOCAL health-check connection.
    }
    if (ver_cmd & 0x0f) != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsupported PROXY v2 command.",
        ));
    }
    match fam_proto & 0xf0 {
        0x10 if payload.len() >= 12 => {
            let ip = Ipv4Addr::new(payload[0], payload[1], payload[2], payload[3]);
            let port = u16::from_be_bytes([payload[8], payload[9]]);
            Ok(SocketAddr::new(IpAddr::V4(ip), port))
        }
        0x20 if payload.len() >= 36 => {
            let octets: [u8; 16] = payload[0..16].try_into().unwrap();
            let port = u16::from_be_bytes([payload[32], payload[33]]);
            Ok(SocketAddr::new(canonical_ip(IpAddr::V6(Ipv6Addr::from(octets))), port))
        }
        _ => Ok(peer),
    }
}

fn resolve_xff_tokens<'a>(
    peer_ip: IpAddr,
    trusted_proxies: &[IpAddr],
    tokens: impl DoubleEndedIterator<Item = &'a str>,
) -> Result<IpAddr, &'static str> {
    let mut last_valid: Option<IpAddr> = None;
    for raw in tokens.rev() {
        let tok = raw.trim();
        if tok.is_empty() {
            continue;
        }
        let ip = tok
            .parse::<IpAddr>()
            .map(canonical_ip)
            .map_err(|_| "Malformed X-Forwarded-For header from trusted proxy.")?;
        last_valid = Some(ip);
        if !is_trusted_proxy(ip, trusted_proxies) {
            return Ok(ip);
        }
    }
    Ok(last_valid.unwrap_or(peer_ip))
}

/// Resolve client IP across all `X-Forwarded-For` header lines right-to-left
/// when the TCP peer is explicitly trusted. Fails closed on malformed entries.
pub fn resolve_client_ip_headers(
    peer: SocketAddr,
    trusted_proxies: &[IpAddr],
    headers: &HeaderMap,
) -> Result<IpAddr, &'static str> {
    let peer_ip = canonical_ip(peer.ip());
    if !is_trusted_proxy(peer_ip, trusted_proxies) {
        return Ok(peer_ip);
    }
    let mut tokens: Vec<&str> = Vec::new();
    for val in headers.get_all("x-forwarded-for") {
        let s = val
            .to_str()
            .map_err(|_| "Malformed X-Forwarded-For header from trusted proxy.")?;
        tokens.extend(s.split(','));
    }
    resolve_xff_tokens(peer_ip, trusted_proxies, tokens.into_iter())
}

/// Extract a client IP from a single `X-Forwarded-For` value right-to-left.
pub fn resolve_client_ip(
    peer: SocketAddr,
    trusted_proxies: &[IpAddr],
    x_forwarded_for: Option<&str>,
) -> IpAddr {
    let peer_ip = canonical_ip(peer.ip());
    if !is_trusted_proxy(peer_ip, trusted_proxies) {
        return peer_ip;
    }
    let Some(raw) = x_forwarded_for else {
        return peer_ip;
    };
    resolve_xff_tokens(peer_ip, trusted_proxies, raw.split(',')).unwrap_or(peer_ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[tokio::test]
    async fn parses_proxy_v1_and_v2_headers() {
        let fallback: SocketAddr = "127.0.0.1:9999".parse().unwrap();
        let v1 = b"PROXY TCP4 203.0.113.10 198.51.100.1 44321 443\r\n";
        let got_v1 = read_proxy_protocol(&mut v1.as_slice(), fallback)
            .await
            .unwrap();
        assert_eq!(got_v1, "203.0.113.10:44321".parse().unwrap());

        let mut v2 = Vec::new();
        v2.extend_from_slice(V2_SIGNATURE);
        v2.extend_from_slice(&[0x21, 0x11, 0x00, 0x0c]);
        v2.extend_from_slice(&[198, 51, 100, 42, 127, 0, 0, 1]);
        v2.extend_from_slice(&51234u16.to_be_bytes());
        v2.extend_from_slice(&443u16.to_be_bytes());
        let got_v2 = read_proxy_protocol(&mut v2.as_slice(), fallback)
            .await
            .unwrap();
        assert_eq!(got_v2, "198.51.100.42:51234".parse().unwrap());
    }

    #[test]
    fn resolves_xff_right_to_left_and_fails_closed() {
        let proxy: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let direct: SocketAddr = "198.51.100.9:40000".parse().unwrap();
        let trusted = [proxy.ip()];

        // Forged client-prepended 127.0.0.1 must resolve to the rightmost untrusted hop.
        let mut h = HeaderMap::new();
        h.append("x-forwarded-for", HeaderValue::from_static("127.0.0.1, 203.0.113.9, 127.0.0.1"));
        assert_eq!(
            resolve_client_ip_headers(proxy, &trusted, &h).unwrap(),
            "203.0.113.9".parse::<IpAddr>().unwrap()
        );

        // Multiple header lines concatenated in wire order.
        let mut hm = HeaderMap::new();
        hm.append("x-forwarded-for", HeaderValue::from_static("127.0.0.1"));
        hm.append("x-forwarded-for", HeaderValue::from_static("203.0.113.42"));
        assert_eq!(
            resolve_client_ip_headers(proxy, &trusted, &hm).unwrap(),
            "203.0.113.42".parse::<IpAddr>().unwrap()
        );

        // Malformed entry from trusted proxy fails closed.
        let mut bad = HeaderMap::new();
        bad.append("x-forwarded-for", HeaderValue::from_static("not-an-ip, 127.0.0.1"));
        assert!(resolve_client_ip_headers(proxy, &trusted, &bad).is_err());

        // Untrusted direct peer cannot spoof XFF.
        assert_eq!(
            resolve_client_ip_headers(direct, &trusted, &hm).unwrap(),
            direct.ip()
        );
    }
}
