use super::*;
#[path = "server_lock_tests.rs"]
mod lock_tests;
use crate::sandbox::tls_sni::build_test_client_hello;
use rand::rngs::OsRng;
use rand::RngCore;
use std::net::Shutdown;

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
fn proxy_allows_blocks_sni_smuggling_body_framing_and_live_cuts_open_tunnel() {
    // Local server that:
    // - Replies to TLS ClientHello and stays open for live-cut test.
    // - For plain HTTP, checks if peer sent premature EOF (simulating Cloudflare abort-on-FIN!)
    //   and echoes request body for POST.
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in srv.incoming().flatten() {
            thread::spawn(move || {
                let mut s = stream;
                let mut buf = [0u8; 4096];
                let Ok(n) = s.read(&mut buf) else {
                    return;
                };
                if n == 0 {
                    return;
                }
                if buf[0] == 0x16 {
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
                    return;
                }
                // Simulate Cloudflare: if client already half-closed (FIN) on a GET, abort!
                let mut data = buf[..n].to_vec();
                let _ = s.set_read_timeout(Some(Duration::from_millis(20)));
                let mut extra = [0u8; 64];
                match s.read(&mut extra) {
                    Ok(0) => return, // Aborted due to premature FIN!
                    Ok(m) => data.extend_from_slice(&extra[..m]),
                    Err(_) => {}
                }
                let text = String::from_utf8_lossy(&data);
                let body = if text.starts_with("POST ") {
                    if let Some(i) = text.find("\r\n\r\n") {
                        format!("POST_OK:{}", &text[i + 4..])
                    } else {
                        "POST_OK:".to_string()
                    }
                } else {
                    "HELLO_OK".to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes());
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
            bind_tcp_proxy: false,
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

    // 1. Plain HTTP GET succeeds without premature FIN (would fail if upstream was half-closed).
    let resp = proxy_request(
        &proxy_sock,
        &format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n"),
    );
    assert!(resp.contains("200 OK") && resp.contains("HELLO_OK"), "resp={resp}");

    // 2. Content-Length smuggling (extra pipelined request after CL=1) returns 400.
    let smuggled = proxy_request(
        &proxy_sock,
        &format!(
            "POST http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nContent-Length: 1\r\n\r\nXGET http://evil.example.com/ HTTP/1.1\r\n\r\n"
        ),
    );
    assert!(smuggled.starts_with("HTTP/1.1 400"), "smuggled={smuggled}");

    // 3. Valid POST with exact Content-Length and valid chunked POST succeed.
    let post_ok = proxy_request(
        &proxy_sock,
        &format!("POST http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nContent-Length: 5\r\n\r\nabcde"),
    );
    assert!(post_ok.contains("200 OK") && post_ok.contains("POST_OK:abcde"), "post_ok={post_ok}");

    let chunk_ok = proxy_request(
        &proxy_sock,
        &format!("POST http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nhi!\r\n0\r\n\r\n"),
    );
    assert!(chunk_ok.contains("200 OK"), "chunk_ok={chunk_ok}");

    // 4. CONNECT to explicit IP literal without SNI is allowed (RFC 6066).
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        let req = format!("CONNECT 127.0.0.1:{srv_port} HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut head = [0u8; 64];
        let n = s.read(&mut head).unwrap();
        assert!(std::str::from_utf8(&head[..n]).unwrap().starts_with("HTTP/1.1 200"));
        let no_sni = build_test_client_hello(None);
        s.write_all(&no_sni).unwrap();
        let mut ack = [0u8; 64];
        let m = s.read(&mut ack).unwrap();
        assert_eq!(&ack[..m], b"TLS_HELLO_RECEIVED");
    }

    // 5. CONNECT with matching SNI succeeds, and live reload to "none" cuts the open tunnel.
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!("CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut head = [0u8; 64];
        let n = s.read(&mut head).unwrap();
        assert!(std::str::from_utf8(&head[..n]).unwrap().starts_with("HTTP/1.1 200"));
        s.write_all(&build_test_client_hello(Some("localhost"))).unwrap();
        let mut ack = [0u8; 64];
        let m = s.read(&mut ack).unwrap();
        assert_eq!(&ack[..m], b"TLS_HELLO_RECEIVED");

        reload_proxy(&ctl_sock, "none", &[]).unwrap();
        let mut after = [0u8; 64];
        let r = s.read(&mut after);
        assert!(matches!(r, Ok(0) | Err(_)), "open tunnel should be cut, got {r:?}");
    }

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn proxy_blocks_ssrf_non_80_http_non_443_connect_at_sign_and_caps_blocked_log() {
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
            bind_tcp_proxy: false,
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

    // SSRF loopback blocked with 403.
    let resp = proxy_request(
        &proxy_sock,
        "GET http://127.0.0.1/ HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
    );
    assert!(resp.starts_with("HTTP/1.1 403") && resp.contains("SSRF protection"), "resp={resp}");

    // Non-80 plain HTTP blocked with 403.
    let http_8080 = proxy_request(
        &proxy_sock,
        "GET http://github.com:8080/ HTTP/1.1\r\nHost: github.com:8080\r\n\r\n",
    );
    assert!(http_8080.starts_with("HTTP/1.1 403") && http_8080.contains("port 80"), "http_8080={http_8080}");

    // Non-443 CONNECT blocked with 403.
    let ssh = proxy_request(
        &proxy_sock,
        "CONNECT github.com:22 HTTP/1.1\r\nHost: github.com:22\r\n\r\n",
    );
    assert!(ssh.starts_with("HTTP/1.1 403") && ssh.contains("port 443"), "ssh={ssh}");

    // '@' in CONNECT target returns 400 and is not echoed in X-Backmux-Blocked.
    let at_conn = proxy_request(
        &proxy_sock,
        "CONNECT user@github.com:443 HTTP/1.1\r\nHost: github.com:443\r\n\r\n",
    );
    assert!(at_conn.starts_with("HTTP/1.1 400") && !at_conn.contains("X-Backmux-Blocked"), "at_conn={at_conn}");

    // Pre-fill blocked.log past 1 MiB and verify one final "log full\n" line stops further growth.
    let log_path = dir.join("blocked.log");
    fs::write(&log_path, vec![b'x'; 1024 * 1024]).unwrap();
    let _ = proxy_request(&proxy_sock, "GET http://blocked1.example.com/ HTTP/1.1\r\nHost: blocked1.example.com\r\n\r\n");
    let len_after_first = fs::metadata(&log_path).unwrap().len();
    let _ = proxy_request(&proxy_sock, "GET http://blocked2.example.com/ HTTP/1.1\r\nHost: blocked2.example.com\r\n\r\n");
    let len_after_second = fs::metadata(&log_path).unwrap().len();
    assert_eq!(len_after_first, len_after_second, "blocked.log must not grow past cap");
    let tail = fs::read(&log_path).unwrap();
    assert!(tail.ends_with(b"log full\n"));

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn proxy_relays_early_401_response_during_large_upload() {
    // Local server that immediately returns 401 Unauthorized and closes without reading the 2 MiB body.
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((mut s, _)) = srv.accept() {
            let mut head = [0u8; 512];
            let _ = s.read(&mut head);
            let _ = s.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 12\r\nConnection: close\r\n\r\nUnauthorized",
            );
            let _ = s.flush();
            // RFC 9112 §9.6 lingering close so unread upload bytes do not
            // trigger TCP RST before the proxy reads the early 401 response.
            let _ = s.shutdown(Shutdown::Write);
            let mut drain = [0u8; 4096];
            while let Ok(n) = s.read(&mut drain) {
                if n == 0 {
                    break;
                }
            }
        }
    });

    let dir = temp_dir("bm-proxy-early401");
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
            allow_hosts: vec!["127.0.0.1".to_string()],
            ports: vec![],
            allow_loopback: true,
            bind_tcp_proxy: false,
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
    let mut client = connect_unix_nofollow(&proxy_sock).unwrap();
    let mut writer = client.try_clone().unwrap();

    let body_len = 2 * 1024 * 1024usize;
    let header = format!(
        "POST http://127.0.0.1:{srv_port}/upload HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nContent-Length: {body_len}\r\n\r\n"
    );
    let tx = thread::spawn(move || {
        let _ = writer.write_all(header.as_bytes());
        let chunk = vec![b'A'; 32 * 1024];
        let mut sent = 0;
        while sent < body_len {
            let take = (body_len - sent).min(chunk.len());
            if writer.write_all(&chunk[..take]).is_err() {
                break;
            }
            sent += take;
        }
    });

    let mut resp = String::new();
    client.read_to_string(&mut resp).unwrap();
    let _ = tx.join();
    drop(client);

    assert!(
        resp.starts_with("HTTP/1.1 401 Unauthorized") && resp.ends_with("Unauthorized"),
        "expected early 401 response, got: {resp:?}"
    );

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn connect_revoked_before_client_hello_sends_zero_bytes_upstream() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    let upstream_bytes = Arc::new(AtomicUsize::new(0));
    let ub_clone = Arc::clone(&upstream_bytes);
    thread::spawn(move || {
        for mut s in srv.incoming().flatten() {
            let ub = Arc::clone(&ub_clone);
            thread::spawn(move || {
                let mut buf = [0u8; 512];
                if let Ok(n) = s.read(&mut buf) {
                    ub.fetch_add(n, Ordering::Relaxed);
                }
            });
        }
    });

    let dir = temp_dir("bm-proxy-revoke-hello");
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
            allow_hosts: vec!["localhost".to_string()],
            ports: vec![],
            allow_loopback: true,
            bind_tcp_proxy: false,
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

    let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let req = format!("CONNECT localhost:{srv_port} HTTP/1.1\r\nHost: localhost:{srv_port}\r\n\r\n");
    s.write_all(req.as_bytes()).unwrap();
    let mut head = [0u8; 64];
    let n = s.read(&mut head).unwrap();
    assert!(std::str::from_utf8(&head[..n]).unwrap().starts_with("HTTP/1.1 200"));

    // Disconnect BEFORE sending ClientHello.
    reload_proxy(&ctl_sock, "none", &[]).unwrap();

    // Now send a valid ClientHello; proxy must recheck policy and close without touching upstream.
    let _ = s.write_all(&build_test_client_hello(Some("localhost")));
    let mut resp = [0u8; 64];
    let r = s.read(&mut resp);
    assert!(matches!(r, Ok(0) | Err(_)), "revoked CONNECT must close, got {r:?}");
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        upstream_bytes.load(Ordering::Relaxed),
        0,
        "zero bytes may reach upstream after disconnect"
    );

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn tcp_loopback_proxy_allows_and_blocks_hosts() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((mut s, _)) = srv.accept() {
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK");
        }
    });

    let dir = temp_dir("bm-tcp-proxy");
    let mut ready_pipe = [-1i32; 2];
    let mut life_pipe = [-1i32; 2];
    assert_eq!(unsafe { libc::pipe(ready_pipe.as_mut_ptr()) }, 0);
    assert_eq!(unsafe { libc::pipe(life_pipe.as_mut_ptr()) }, 0);

    let srv_dir = dir.clone();
    let server_thread = thread::spawn(move || {
        let _ = run_proxy_server(ProxyServerConfig {
            sandbox_dir: srv_dir,
            network_name: "default".to_string(),
            allow_hosts: vec!["127.0.0.1".to_string()],
            ports: vec![],
            allow_loopback: true,
            bind_tcp_proxy: true,
            ready_fd: ready_pipe[1],
            life_fd: life_pipe[0],
        });
    });

    let mut ready_buf = [0u8; 32];
    let n = unsafe { libc::read(ready_pipe[0], ready_buf.as_mut_ptr().cast(), ready_buf.len()) };
    unsafe { libc::close(ready_pipe[0]); }
    assert!(n > 1 && ready_buf[0] == b'R');
    let port: u16 = std::str::from_utf8(&ready_buf[1..n as usize]).unwrap().trim().parse().unwrap();
    assert!(port > 0);

    let tcp_req = |req: &str| {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    let ok = tcp_req(&format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nConnection: close\r\n\r\n"));
    assert!(ok.contains("200 OK") && ok.ends_with("OK"), "got: {ok}");
    let blk = tcp_req("GET http://blocked.example/ HTTP/1.1\r\nHost: blocked.example\r\nConnection: close\r\n\r\n");
    assert!(blk.contains("403 Forbidden") && blk.contains("X-Backmux-Blocked: blocked.example"), "got: {blk}");

    unsafe { libc::close(life_pipe[1]); }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}
