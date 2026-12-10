use super::*;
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
    let mut s = UnixStream::connect(sock).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    resp
}

#[test]
fn proxy_allows_blocks_ssrf_and_live_reloads() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in srv.incoming().flatten() {
            let mut s = stream;
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            let _ = s.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\nHELLO_OK",
            );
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
            allow_hosts: vec!["127.0.0.1".to_string()],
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

    let resp = proxy_request(
        &proxy_sock,
        &format!("GET http://127.0.0.1:{srv_port}/ HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n"),
    );
    assert!(resp.contains("200 OK") && resp.contains("HELLO_OK"), "resp={resp}");

    {
        let mut s = UnixStream::connect(&proxy_sock).unwrap();
        let req = format!("CONNECT 127.0.0.1:{srv_port} HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut head = [0u8; 64];
        let n = s.read(&mut head).unwrap();
        let head_str = std::str::from_utf8(&head[..n]).unwrap();
        assert!(head_str.starts_with("HTTP/1.1 200"), "connect head={head_str}");
        s.write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .unwrap();
        let mut body = String::new();
        s.read_to_string(&mut body).unwrap();
        assert!(body.contains("HELLO_OK"), "tunnel body={body}");
    }

    let blocked = proxy_request(
        &proxy_sock,
        "GET http://blocked.example.com/ HTTP/1.1\r\nHost: blocked.example.com\r\n\r\n",
    );
    assert!(blocked.starts_with("HTTP/1.1 403"), "blocked={blocked}");
    assert!(
        blocked.contains("X-Backmux-Blocked: blocked.example.com"),
        "blocked={blocked}"
    );

    reload_proxy(&ctl_sock, "none", &[]).unwrap();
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
    assert!(
        after_conn.contains("200 OK") && after_conn.contains("HELLO_OK"),
        "after_conn={after_conn}"
    );

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn proxy_blocks_loopback_ssrf_when_disabled() {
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
            allow_hosts: vec!["127.0.0.1".to_string()],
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

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}
