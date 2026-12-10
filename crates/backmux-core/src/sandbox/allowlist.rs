//! Host allow-list matching and SSRF / DNS-rebinding IP filtering.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// Compiled network allow-list.
#[derive(Debug, Clone)]
pub struct AllowList {
    network_name: String,
    exact: Vec<String>,
    /// Wildcard suffixes including the leading dot (e.g. `.example.com` for `*.example.com`).
    wildcards: Vec<String>,
}

impl AllowList {
    /// Builds an allow-list from host patterns (exact host, IP literal, or `*.domain.tld`).
    pub fn new(network_name: impl Into<String>, hosts: &[String]) -> Self {
        let mut exact = Vec::new();
        let mut wildcards = Vec::new();
        for raw in hosts {
            let norm = normalize_host(raw);
            if norm.is_empty() {
                continue;
            }
            if let Some(rest) = norm.strip_prefix("*.") {
                if !rest.is_empty() && rest.contains('.') {
                    wildcards.push(format!(".{rest}"));
                }
            } else {
                exact.push(norm);
            }
        }
        Self {
            network_name: network_name.into(),
            exact,
            wildcards,
        }
    }

    pub fn network_name(&self) -> &str {
        &self.network_name
    }

    pub fn rule_count(&self) -> usize {
        self.exact.len() + self.wildcards.len()
    }

    /// Case-insensitive host match matching `src/store/networks.c` semantics:
    /// `*.example.com` matches any subdomain (`a.example.com`, `a.b.example.com`)
    /// and never `example.com` itself or `badexample.com`.
    pub fn is_allowed(&self, host: &str) -> bool {
        let norm = normalize_host(host);
        if norm.is_empty() {
            return false;
        }
        if self.exact.iter().any(|r| r == &norm) {
            return true;
        }
        for suffix in &self.wildcards {
            if norm.len() > suffix.len() && norm.ends_with(suffix.as_str()) {
                return true;
            }
        }
        false
    }

    /// True only when `host` is an IP literal explicitly present as an exact rule
    /// (never matched via a wildcard).
    pub fn is_exact_ip_allowed(&self, host: &str) -> bool {
        let norm = normalize_host(host);
        if norm.parse::<IpAddr>().is_err() {
            return false;
        }
        self.exact.iter().any(|r| r == &norm)
    }
}

/// Normalizes a hostname or bracketed IPv6 literal to lowercase without
/// brackets and without an optional trailing DNS root dot (RFC 1034).
pub fn normalize_host(host: &str) -> String {
    let trimmed = host.trim();
    let stripped = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let no_dot = stripped.strip_suffix('.').unwrap_or(stripped);
    no_dot.to_ascii_lowercase()
}

/// Returns `true` if `ip` is a forbidden internal/SSRF target address.
///
/// Always unwraps IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) before checking.
/// Loopback (`127.0.0.0/8`, `::1`) is refused unless `allow_loopback` is true
/// (which is only permitted under `BACKMUX_TESTING` + `BACKMUX_TEST_PROXY_ALLOW_LOOPBACK=1`).
pub fn is_forbidden_ip(ip: IpAddr, allow_loopback: bool) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_v4(v4, allow_loopback),
        IpAddr::V6(v6) => is_forbidden_v6(v6, allow_loopback),
    }
}

fn is_forbidden_v4(v4: Ipv4Addr, allow_loopback: bool) -> bool {
    let o = v4.octets();
    if v4.is_loopback() {
        return !allow_loopback;
    }
    // 0.0.0.0/8 (unspecified / "this network")
    if o[0] == 0 {
        return true;
    }
    // RFC 1918 private: 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16
    if v4.is_private() {
        return true;
    }
    // Link-local: 169.254.0.0/16 (includes cloud metadata 169.254.169.254)
    if v4.is_link_local() {
        return true;
    }
    // Carrier-grade NAT: 100.64.0.0/10
    if o[0] == 100 && (o[1] & 0xc0) == 64 {
        return true;
    }
    // IETF protocol assignments: 192.0.0.0/24
    if o[0] == 192 && o[1] == 0 && o[2] == 0 {
        return true;
    }
    // Benchmarking: 198.18.0.0/15
    if o[0] == 198 && (o[1] == 18 || o[1] == 19) {
        return true;
    }
    // Multicast (224.0.0.0/4) and broadcast (255.255.255.255) and reserved (240.0.0.0/4)
    if v4.is_multicast() || v4.is_broadcast() || o[0] >= 240 {
        return true;
    }
    false
}

fn is_forbidden_v6(v6: Ipv6Addr, allow_loopback: bool) -> bool {
    // Unwrap IPv4-mapped IPv6 (::ffff:a.b.c.d).
    if let Some(v4) = v6.to_ipv4_mapped() {
        return is_forbidden_v4(v4, allow_loopback);
    }
    if v6.is_loopback() {
        return !allow_loopback;
    }
    if v6.is_unspecified() || v6.is_multicast() {
        return true;
    }
    let segs = v6.segments();
    // Unwrap deprecated IPv4-compatible IPv6 (::/96, e.g. ::127.0.0.1, ::10.0.0.1).
    if segs[0..6] == [0; 6] {
        let v4 = Ipv4Addr::new(
            (segs[6] >> 8) as u8,
            (segs[6] & 0xff) as u8,
            (segs[7] >> 8) as u8,
            (segs[7] & 0xff) as u8,
        );
        return is_forbidden_v4(v4, allow_loopback);
    }
    // NAT64 well-known prefix (64:ff9b::/96) and local-use prefix (64:ff9b:1::/48)
    if segs[0] == 0x0064 && segs[1] == 0xff9b && (segs[2..6] == [0; 4] || segs[2] == 0x0001) {
        return true;
    }
    // IPv4-translated addresses: ::ffff:0:0:0/96
    if segs[0..4] == [0; 4] && segs[4] == 0xffff && segs[5] == 0 {
        return true;
    }
    // Teredo tunneling prefix: 2001::/32
    if segs[0] == 0x2001 && segs[1] == 0x0000 {
        return true;
    }
    // 6to4 tunneling prefix: 2002::/16
    if segs[0] == 0x2002 {
        return true;
    }
    // Unique local addresses: fc00::/7
    if (segs[0] & 0xfe00) == 0xfc00 {
        return true;
    }
    // Link-local unicast: fe80::/10
    if (segs[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    // Site-local deprecated: fec0::/10
    if (segs[0] & 0xffc0) == 0xfec0 {
        return true;
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    SsrfBlocked(IpAddr),
    DnsFailed(String),
}

/// Resolves `(host, port)` on the host side and validates EVERY resolved IP
/// against the SSRF filter. Returns the validated `SocketAddr` list so the
/// caller connects directly to the checked IP (preventing DNS rebinding).
pub fn resolve_and_validate(
    host: &str,
    port: u16,
    allow_loopback: bool,
) -> Result<Vec<SocketAddr>, ResolveError> {
    let clean = normalize_host(host);
    if clean.is_empty() {
        return Err(ResolveError::DnsFailed("empty host".to_string()));
    }
    // Fast path for IP literals so we don't depend on DNS.
    if let Ok(ip) = clean.parse::<IpAddr>() {
        if is_forbidden_ip(ip, allow_loopback) {
            return Err(ResolveError::SsrfBlocked(ip));
        }
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let iter = (clean.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| ResolveError::DnsFailed(e.to_string()))?;
    let mut addrs = Vec::new();
    for sa in iter {
        if is_forbidden_ip(sa.ip(), allow_loopback) {
            return Err(ResolveError::SsrfBlocked(sa.ip()));
        }
        addrs.push(sa);
    }
    if addrs.is_empty() {
        return Err(ResolveError::DnsFailed("no addresses resolved".to_string()));
    }
    Ok(addrs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_wildcard_matching() {
        let al = AllowList::new(
            "test",
            &[
                "api.anthropic.com".to_string(),
                "*.github.com".to_string(),
                "127.0.0.1".to_string(),
            ],
        );
        assert!(al.is_allowed("api.anthropic.com"));
        assert!(al.is_allowed("api.anthropic.com."));
        assert!(al.is_allowed("API.ANTHROPIC.COM"));
        assert!(!al.is_allowed("anthropic.com"));
        assert!(!al.is_allowed("evil-api.anthropic.com"));

        assert!(al.is_allowed("raw.github.com"));
        assert!(al.is_allowed("raw.github.com."));
        assert!(al.is_allowed("a.b.github.com"));
        assert!(al.is_allowed("RAW.GITHUB.COM"));
        assert!(!al.is_allowed("github.com"));
        assert!(!al.is_allowed("badgithub.com"));

        assert!(al.is_allowed("127.0.0.1"));
        assert!(!al.is_allowed("127.0.0.2"));
    }

    #[test]
    fn ssrf_blocks_private_loopback_link_local_and_v4_mapped() {
        let always_blocked = [
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.1",
            "169.254.169.254",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.1",
            "255.255.255.255",
            "100.64.0.1",
            "192.0.0.1",
            "198.18.0.1",
            "198.19.255.254",
            "::",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "64:ff9b::1.1.1.1",
            "64:ff9b:1::1",
            "::ffff:0:127.0.0.1",
            "2001:0::1",
            "2002:7f00:0001::1",
            "::10.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:192.168.1.1",
            "::ffff:169.254.169.254",
        ];
        for s in always_blocked {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_forbidden_ip(ip, false), "expected {s} blocked");
            assert!(
                is_forbidden_ip(ip, true),
                "expected {s} blocked even with allow_loopback"
            );
        }

        for s in ["127.0.0.1", "127.0.0.2", "::1", "::ffff:127.0.0.1", "::127.0.0.1"] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(
                is_forbidden_ip(ip, false),
                "expected loopback {s} blocked by default"
            );
            assert!(
                !is_forbidden_ip(ip, true),
                "expected loopback {s} allowed when allow_loopback=true"
            );
        }

        for s in ["1.1.1.1", "8.8.8.8", "140.82.121.4", "2606:4700:4700::1111"] {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!is_forbidden_ip(ip, false), "expected public {s} allowed");
        }
    }
}
