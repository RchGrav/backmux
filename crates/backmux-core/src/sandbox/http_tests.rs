use super::*;

#[test]
fn parses_connect_and_http_requests() {
    assert_eq!(
        parse_request_line("CONNECT api.anthropic.com:443 HTTP/1.1"),
        Ok(ProxyTarget::Connect {
            host: "api.anthropic.com".to_string(),
            port: 443,
        })
    );
    assert!(parse_request_line("CONNECT user@api.anthropic.com:443 HTTP/1.1").is_err());
    assert_eq!(
        parse_request_line("GET http://example.com:8080/hello?x=1 HTTP/1.1"),
        Ok(ProxyTarget::Http {
            method: "GET".to_string(),
            host: "example.com".to_string(),
            port: 8080,
            path: "/hello?x=1".to_string(),
            version: "HTTP/1.1".to_string(),
        })
    );
    assert!(parse_request_line("GET /relative HTTP/1.1").is_err());
    assert!(parse_request_line("GET http://user:pass@example.com/ HTTP/1.1").is_err());
}

#[test]
fn validates_rfc9112_headers_ipv6_host_and_blocks_smuggling() {
    let ok = validate_and_rewrite_headers(
        "Host: EXAMPLE.COM.\r\nUser-Agent: test\r\nProxy-Connection: keep-alive\r\n",
        "example.com",
        80,
        "HTTP/1.1",
    )
    .unwrap();
    assert_eq!(ok.lines[0], "Host: example.com");
    assert!(ok.lines.contains(&"Connection: close".to_string()));
    assert!(!ok
        .lines
        .iter()
        .any(|h| h.to_ascii_lowercase().starts_with("proxy-")));

    // IPv6 literal Host header gets bracketed.
    let v6 = validate_and_rewrite_headers("Host: [2606:4700::1]:8080\r\n", "2606:4700::1", 8080, "HTTP/1.1")
        .unwrap();
    assert_eq!(v6.lines[0], "Host: [2606:4700::1]:8080");

    // Host mismatch and duplicate Host refused.
    assert!(validate_and_rewrite_headers("Host: evil.com\r\n", "example.com", 80, "HTTP/1.1").is_err());
    assert!(validate_and_rewrite_headers(
        "Host: example.com\r\nHost: example.com\r\n",
        "example.com",
        80,
        "HTTP/1.1",
    )
    .is_err());

    // RFC 9112: bare LF, obs-fold SP/HTAB, whitespace before ':', HTTP/1.0 + TE refused.
    assert!(validate_and_rewrite_headers("User-Agent: a\nX-Foo: b", "example.com", 80, "HTTP/1.1").is_err());
    assert!(validate_and_rewrite_headers("User-Agent: a\r\n continued", "example.com", 80, "HTTP/1.1").is_err());
    assert!(validate_and_rewrite_headers("User-Agent: a\r\n\tcontinued", "example.com", 80, "HTTP/1.1").is_err());
    assert!(validate_and_rewrite_headers("User-Agent : a\r\n", "example.com", 80, "HTTP/1.1").is_err());
    assert!(validate_and_rewrite_headers("Transfer-Encoding: chunked\r\n", "example.com", 80, "HTTP/1.0").is_err());

    // Conflicting CL + TE refused.
    assert!(validate_and_rewrite_headers(
        "Content-Length: 5\r\nTransfer-Encoding: chunked\r\n",
        "example.com",
        80,
        "HTTP/1.1",
    )
    .is_err());
}
