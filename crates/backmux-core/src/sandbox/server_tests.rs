use super::*;
use crate::sandbox::tls_sni::build_test_client_hello;
use rand::rngs::OsRng;
use rand::RngCore;

fn temp_dir(prefix: &str) -> PathBuf {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ))
}

fn proxy_request(sock: &Path, req: &str) -> String {
    let mut s = connect_unix_nofollow(sock).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    resp
}

#[test]
fn proxy_allows_blocks_sni_smuggling_and_live_cuts_open_tunnel() {
    // Local echo/HTTP test server on 127.0.0.1:0.
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in srv.incoming().flatten() {
            thread::spawn(move || {
                let mut s = stream;
                let mut buf = [0u8; 2048];
                let Ok(n) = s.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                if buf[0] == 0x16 {
                    // TLS ClientHello received over CONNECT tunnel: reply and keep open for live-cut test.
                    let _ = s.write_all(b"TLS_HELLO_RECEIVED");
                    loop {
                        match s.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(m) => {
                                if s.write_all(&buf[..m]).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                } else {
                    let _ = s.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nHELLO_OK",
                    );
                }
            });
        }
    });

    let dir = temp_dir("bm-proxy-test");
    let mut ready_pipe = [-1i32; 2];
    let mut life_pipe = [-1i32; 2];
    unsafe {
        assert_eq!(libc::pipe(ready_pipe.as_mut_ptr()), 0);
        assert_eq!(libc::pipe(life_pipe.as_mut_ptr()), 0);
    }

    let dir_clone = dir.clone();
    let server_thread = thread::spawn(move || {
        run_proxy_server(ProxyServerConfig {
            sandbox_dir: dir_clone,
            network_name: "testallow".to_string(),
            allow_hosts: vec!["127.0.0.1".to_string(), "localhost".to_string()],
            ports: vec![],
            allow_loopback: true,
            ready_fd: ready_pipe[1],
            life_fd: life_pipe[0],
        })
        .unwrap();
    });

    let mut b = [0u8; 1];
    unsafe {
        assert_eq!(libc::read(ready_pipe[0], b.as_mut_ptr().cast(), 1), 1);
        libc::close(ready_pipe[0]);
    }
    assert_eq!(b[0], b'R');

    let proxy_sock = dir.join("bridge/proxy.sock");
    let ctl_sock = dir.join("ctl.sock");

    // 1. Allowed plain HTTP GET returns 200 + HELLO_OK.
    let resp = proxy_request(
        &proxy_sock,
        &format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n"),
    );
    assert!(resp.contains("200 OK") && resp.contains("HELLO_OK"), "resp={resp}");

    // 2. Host header mismatch and duplicate Host header refused with 400.
    let mismatch = proxy_request(
        &proxy_sock,
        &format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: evil.example.com\r\n\r\n"),
    );
    assert!(mismatch.starts_with("HTTP/1.1 400"), "mismatch={mismatch}");
    let dup = proxy_request(
        &proxy_sock,
        &format!(
            "GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n"
        ),
    );
    assert!(dup.starts_with("HTTP/1.1 400"), "dup={dup}");

    // 3. CONNECT with mismatched SNI or non-TLS is closed without reaching upstream.
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        let req = format!("CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut head = [0u8; 64];
        let n = s.read(&mut head).unwrap();
        assert!(std::str::from_utf8(&head[..n]).unwrap().starts_with("HTTP/1.1 200"));
        let bad_hello = build_test_client_hello(Some("evil.example.com"));
        let _ = s.write_all(&bad_hello);
        let mut reply = Vec::new();
        let _ = s.read_to_end(&mut reply);
        assert!(reply.is_empty(), "mismatched SNI should not reach upstream: {reply:?}");
    }

    // 4. CONNECT with matching SNI succeeds, and live reload to "none" cuts the open tunnel!
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!("CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut head = [0u8; 64];
        let n = s.read(&mut head).unwrap();
        assert!(std::str::from_utf8(&head[..n]).unwrap().starts_with("HTTP/1.1 200"));

        let good_hello = build_test_client_hello(Some("localhost"));
        s.write_all(&good_hello).unwrap();
        let mut ack = [0u8; 64];
        let m = s.read(&mut ack).unwrap();
        assert_eq!(&ack[..m], b"TLS_HELLO_RECEIVED");

        // Now revoke allow-list while tunnel is still open!
        reload_proxy(&ctl_sock, "none", &[]).unwrap();
        let mut after = [0u8; 64];
        let r = s.read(&mut after);
        assert!(
            matches!(r, Ok(0) | Err(_)),
            "open tunnel should be cut on disconnect, got {r:?}"
        );
    }

    // 5. Subsequent request after disconnect is 403; reconnect restores 200.
    let after_disc = proxy_request(
        &proxy_sock,
        &format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n"),
    );
    assert!(after_disc.starts_with("HTTP/1.1 403"), "after_disc={after_disc}");

    reload_proxy(&ctl_sock, "testallow", &["127.0.0.1".to_string()]).unwrap();
    let after_conn = proxy_request(
        &proxy_sock,
        &format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n"),
    );
    assert!(after_conn.contains("200 OK") && after_conn.contains("HELLO_OK"));

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn proxy_blocks_loopback_ssrf_and_non_443_connect() {
    let dir = temp_dir("bm-proxy-ssrf");
    let mut ready_pipe = [-1i32; 2];
    let mut life_pipe = [-1i32; 2];
    unsafe {
        assert_eq!(libc::pipe(ready_pipe.as_mut_ptr()), 0);
        assert_eq!(libc::pipe(life_pipe.as_mut_ptr()), 0);
    }

    let dir_clone = dir.clone();
    let server_thread = thread::spawn(move || {
        run_proxy_server(ProxyServerConfig {
            sandbox_dir: dir_clone,
            network_name: "evil".to_string(),
            allow_hosts: vec!["127.0.0.1".to_string(), "github.com".to_string()],
            ports: vec![],
            allow_loopback: false,
            ready_fd: ready_pipe[1],
            life_fd: life_pipe[0],
        })
        .unwrap();
    });

    let mut b = [0u8; 1];
    unsafe {
        assert_eq!(libc::read(ready_pipe[0], b.as_mut_ptr().cast(), 1), 1);
        libc::close(ready_pipe[0]);
    }
    assert_eq!(b[0], b'R');

    let proxy_sock = dir.join("bridge/proxy.sock");
    let resp = proxy_request(
        &proxy_sock,
        "GET http://127.0.0.1:80/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(resp.starts_with("HTTP/1.1 403"), "ssrf resp={resp}");
    assert!(resp.contains("SSRF protection"), "ssrf resp={resp}");

    let ssh = proxy_request(
        &proxy_sock,
        "CONNECT github.com:22 HTTP/1.1\r\nHost: github.com:22\r\n\r\n",
    );
    assert!(ssh.starts_with("HTTP/1.1 403"), "ssh resp={ssh}");
    assert!(ssh.contains("port 443"), "ssh resp={ssh}");

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}
