//! HTTP header extraction, loopback bootstrap checks, origin/CSRF guards,
//! step-up policy, and agent-origin approval fencing.
use super::auth::AGENT_HEADER;
use super::auth_config::is_loopback_ip;
use axum::http::{header, HeaderMap};
use std::net::IpAddr;

/// True for trust-boundary actions that require step-up verification (blocked on `LoopbackAuto`).
pub fn is_step_up_action(action: &str, args: &serde_json::Value) -> bool {
    if action.starts_with("vault.") || action.starts_with("peer.") {
        return true;
    }
    if matches!(
        action,
        "remote.approve" | "remote.revoke" | "remote.chmod" | "todo.master"
    ) {
        return true;
    }
    if matches!(
        action,
        "persona.set_role" | "persona.retire" | "persona.consolidate" | "persona.whammy"
    ) {
        return true;
    }
    if action == "todo.unlock" && args["force"].as_bool() == Some(true) {
        return true;
    }
    if action == "web.control" {
        if args.get("trusted_proxies").is_some() {
            return true;
        }
        for key in ["http_only_addr", "https_addr", "http_addr"] {
            if let Some(raw) = args[key].as_str() {
                let ip_ok = raw
                    .parse::<std::net::SocketAddr>()
                    .is_ok_and(|sa| is_loopback_ip(sa.ip()));
                if !ip_ok {
                    return true;
                }
            }
        }
    }
    false
}

/// True when an agent-originated caller is attempting to self-approve a Human Review gate.
pub fn is_agent_approval_blocked(
    headers: &HeaderMap,
    action: &str,
    args: &serde_json::Value,
) -> bool {
    if !headers.contains_key(AGENT_HEADER) {
        return false;
    }
    if matches!(
        action,
        "persona.set_role" | "persona.retire" | "persona.consolidate" | "persona.whammy"
    ) {
        return true;
    }
    if action == "issue.update" {
        return matches!(args["action"].as_str(), Some("approve" | "accept" | "done"));
    }
    if action == "todo.update" && args["action"].as_str() == Some("state") {
        return matches!(args["state"].as_str(), Some("Merging" | "Done"));
    }
    false
}

pub fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let auth = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    auth.strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for pair in raw.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

pub fn extract_host_only(host_header: &str) -> &str {
    let h = host_header.trim();
    if let Some(rest) = h.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &h[..end + 2];
        }
    }
    h.split(':').next().unwrap_or(h)
}

/// True only when `Host` names `127.0.0.1`, `[::1]`, or `localhost` (DNS-rebinding defense).
pub fn is_valid_loopback_host(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let host = extract_host_only(raw);
    host.eq_ignore_ascii_case("127.0.0.1")
        || host.eq_ignore_ascii_case("localhost")
        || host == "[::1]"
}

const FORWARDING_HEADERS: [&str; 9] = [
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-forwarded-port",
    "x-real-ip",
    "via",
    "true-client-ip",
    "cf-connecting-ip",
];

/// True when any reverse-proxy forwarding header is present on the request.
pub fn has_forwarding_headers(headers: &HeaderMap) -> bool {
    FORWARDING_HEADERS.iter().any(|h| headers.contains_key(*h))
}

/// True only for direct browser HTML navigations to a pure loopback listener
/// (no proxy mode, loopback TCP peer & client IP, no forwarding headers, valid loopback `Host`).
pub fn can_auto_bootstrap_loopback(
    listener_is_loopback: bool,
    proxy_enabled: bool,
    peer_ip: Option<IpAddr>,
    client_ip: Option<IpAddr>,
    headers: &HeaderMap,
) -> bool {
    if !listener_is_loopback || proxy_enabled || has_forwarding_headers(headers) {
        return false;
    }
    if !peer_ip.is_some_and(is_loopback_ip)
        || !client_ip.is_some_and(is_loopback_ip)
        || !is_valid_loopback_host(headers)
    {
        return false;
    }
    if let Some(site) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        if !matches!(
            site.trim().to_ascii_lowercase().as_str(),
            "none" | "same-origin"
        ) {
            return false;
        }
    }
    if let Some(mode) = headers.get("sec-fetch-mode").and_then(|v| v.to_str().ok()) {
        return mode.trim().eq_ignore_ascii_case("navigate");
    }
    headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|a| a.to_ascii_lowercase().contains("text/html"))
}

/// Reject cross-origin state-changing requests when an `Origin` header is supplied.
pub fn check_same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true; // Non-browser CLI/API clients omit Origin.
    };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let origin_host = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .map(|rest| rest.split('/').next().unwrap_or(rest));
    origin_host.is_some_and(|oh| oh.eq_ignore_ascii_case(host.trim()))
}

#[cfg(test)]
mod persona_tests {
    use super::*;
    use crate::web::auth::{action_allowed, Role};

    #[test]
    fn honor_governance_requires_operator_step_up_and_blocks_agent_headers() {
        let mut agent = HeaderMap::new();
        agent.insert(AGENT_HEADER, "test".parse().unwrap());
        for action in [
            "persona.set_role",
            "persona.retire",
            "persona.consolidate",
            "persona.whammy",
        ] {
            assert!(action_allowed(Role::Operator, action));
            assert!(!action_allowed(Role::Viewer, action));
            assert!(is_step_up_action(action, &serde_json::json!({})));
            assert!(is_agent_approval_blocked(
                &agent,
                action,
                &serde_json::json!({})
            ));
        }
        assert!(action_allowed(Role::Operator, "todo.review"));
        assert!(!action_allowed(Role::Viewer, "todo.review"));
        assert!(!action_allowed(Role::Operator, "persona.award"));
    }
}
