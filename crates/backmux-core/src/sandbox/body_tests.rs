use super::*;
use crate::sandbox::allowlist::AllowList;
use crate::sandbox::http::init_blocked_log;
use crate::sandbox::policy_watch::PolicyStore;
use crate::sandbox::relay::relay_with_policy;
use crate::sandbox::server::{reload_proxy, run_proxy_server, ProxyServerConfig};
use crate::sandbox::unix_sock::connect_unix_nofollow;
use rand::rngs::OsRng;
use rand::RngCore;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

fn temp_dir(prefix: &str) -> PathBuf {
    let mut r = [0u8; 8];
    OsRng.fill_bytes(&mut r);
    std::env::temp_dir().join(format!(
        "{prefix}-{}-{:016x}",
        std::process::id(),
        u64::from_le_bytes(r)
    ))
}

#[test]
fn strict_chunked_rejects_spaces_bare_lf_and_obs_fold_trailers() {
    let mut out = Vec::new();
    // Leading/trailing spaces around hex chunk size rejected.
    assert!(ChunkParser::new(b" 3 \r\nabc\r\n0\r\n\r\n").step(&mut out, 0).is_err());
    // Bare LF in chunk extension rejected.
    assert!(ChunkParser::new(b"3;ext=1\nabc\r\n0\r\n\r\n").step(&mut out, 0).is_err());
    // Obs-fold trailer line rejected.
    assert!(ChunkParser::new(b"0\r\nX-A: 1\r\n cont\r\n\r\n").step(&mut out, 0).is_err());
    // Bare CR in trailer rejected.
    assert!(ChunkParser::new(b"0\r\nX-A: 1\rX-B: 2\r\n\r\n").step(&mut out, 0).is_err());
    // Valid chunked with trailer succeeds.
    out.clear();
    assert_eq!(
        ChunkParser::new(b"3;ext=1\r\nabc\r\n0\r\nX-Checksum: ok\r\n\r\n").step(&mut out, 0),
        Ok(true)
    );
}

#[test]
fn expect_100_continue_and_chunked_live_cut_on_disconnect() {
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
                let head = String::from_utf8_lossy(&buf[..n]);
                if head.contains("Expect: 100-continue") {
                    let _ = s.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
                    let _ = s.flush();
                    let mut body = [0u8; 64];
                    if let Ok(m) = s.read(&mut body) {
                        let got = String::from_utf8_lossy(&body[..m]);
                        let resp_body = format!("GOT:{got}");
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            resp_body.len(),
                            resp_body
                        );
                        let _ = s.write_all(resp.as_bytes());
                    }
                } else {
                    // Chunked slow upload: keep reading until EOF.
                    while let Ok(m) = s.read(&mut buf) {
                        if m == 0 {
                            break;
                        }
                    }
                }
            });
        }
    });

    let dir = temp_dir("bm-proxy-body");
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
    let ctl_sock = dir.join("ctl.sock");

    // 1. Expect: 100-continue passes 100 Continue through and completes upload.
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let req = format!(
            "POST http://127.0.0.1:{srv_port}/expect HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nExpect: 100-continue\r\nContent-Length: 11\r\n\r\n"
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut cont = [0u8; 64];
        let n = s.read(&mut cont).unwrap();
        assert!(
            std::str::from_utf8(&cont[..n]).unwrap().starts_with("HTTP/1.1 100"),
            "expected 100 Continue"
        );
        s.write_all(b"PAYLOAD_100").unwrap();
        let mut rest = String::new();
        s.read_to_string(&mut rest).unwrap();
        assert!(rest.contains("200 OK") && rest.contains("GOT:PAYLOAD_100"), "rest={rest}");
    }

    // 2. Chunked POST upload is cut immediately when disconnect revokes the allow-list mid-upload.
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!(
            "POST http://127.0.0.1:{srv_port}/chunked HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n"
        );
        s.write_all(req.as_bytes()).unwrap();
        thread::sleep(Duration::from_millis(50));
        reload_proxy(&ctl_sock, "none", &[]).unwrap();
        let mut buf = [0u8; 64];
        let r = s.read(&mut buf);
        assert!(
            matches!(r, Ok(0) | Err(_)),
            "chunked upload should be cut on disconnect, got {r:?}"
        );
    }

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}

#[test]
fn closed_client_relay_uses_near_zero_cpu() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    let srv_thread = thread::spawn(move || {
        if let Ok((_s, _)) = srv.accept() {
            // Keep upstream open for 600ms without sending anything.
            thread::sleep(Duration::from_millis(600));
        }
    });

    let (client_end, proxy_client) = UnixStream::pair().unwrap();
    let upstream = TcpStream::connect(("127.0.0.1", srv_port)).unwrap();
    // Close client side immediately so proxy_client sees POLLHUP!
    drop(client_end);

    let policy = Arc::new(PolicyStore::new(AllowList::new(
        "t",
        &["127.0.0.1".to_string()],
    )));
    let snap = policy.snapshot();
    let ctx = ProxyContext {
        policy,
        allow_loopback: true,
        blocked_log: init_blocked_log(&std::env::temp_dir()),
    };

    let cpu_ms = thread::spawn(move || {
        let mut ts0: libc::timespec = unsafe { std::mem::zeroed() };
        let mut ts1: libc::timespec = unsafe { std::mem::zeroed() };
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts0) };
        relay_with_policy(proxy_client, upstream, &ctx, "127.0.0.1", snap, true);
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts1) };
        let ns0 = (ts0.tv_sec as i64) * 1_000_000_000 + ts0.tv_nsec as i64;
        let ns1 = (ts1.tv_sec as i64) * 1_000_000_000 + ts1.tv_nsec as i64;
        (ns1 - ns0) / 1_000_000
    })
    .join()
    .unwrap();

    srv_thread.join().unwrap();
    assert!(
        cpu_ms < 50,
        "closed-client relay spun CPU ({cpu_ms}ms over 600ms wall time)"
    );
}

#[test]
fn small_chunked_upload_to_slow_upstream_and_early_417_close() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in srv.incoming().flatten() {
            thread::spawn(move || {
                let mut s = stream;
                let mut req = Vec::new();
                let mut buf = [0u8; 2048];
                loop {
                    let Ok(n) = s.read(&mut buf) else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    req.extend_from_slice(&buf[..n]);
                    if req.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let head_end = req.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                let head = String::from_utf8_lossy(&req[..head_end]).to_string();
                if head.contains("Expect: 100-continue") {
                    let _ = s.write_all(
                        b"HTTP/1.1 417 Expectation Failed\r\nContent-Length: 10\r\nConnection: close\r\n\r\nNo 100-cnt",
                    );
                    let _ = s.flush();
                    return;
                }
                // Slow upstream reading 2 KiB every 2 ms until terminal `0\r\n\r\n`.
                let mut body = req[head_end..].to_vec();
                while !body.ends_with(b"\r\n0\r\n\r\n") {
                    thread::sleep(Duration::from_millis(2));
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => return,
                        Ok(m) => body.extend_from_slice(&buf[..m]),
                    }
                }
                let msg = format!("CHUNK_BYTES:{}", body.len());
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    msg.len(),
                    msg
                );
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });

    let dir = temp_dir("bm-proxy-slowchunk");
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

    // 1. Small chunks (1, 10, 100 bytes) > 48 KiB total to slow upstream finish promptly.
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut payload = format!(
            "POST http://127.0.0.1:{srv_port}/slow HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nTransfer-Encoding: chunked\r\n\r\n"
        )
        .into_bytes();
        let head_len = payload.len();
        for _ in 0..400 {
            payload.extend_from_slice(b"1\r\na\r\n");
            payload.extend_from_slice(b"a\r\n0123456789\r\n");
            payload.extend_from_slice(b"64\r\n");
            payload.extend_from_slice(&[b'x'; 100]);
            payload.extend_from_slice(b"\r\n");
        }
        payload.extend_from_slice(b"0\r\n\r\n");
        let expected_wire_body = payload.len() - head_len;

        let t0 = Instant::now();
        s.write_all(&payload).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(8),
            "small-chunked upload stalled ({:?})",
            t0.elapsed()
        );
        assert!(
            resp.contains("200 OK") && resp.contains(&format!("CHUNK_BYTES:{expected_wire_body}")),
            "resp={resp}"
        );
    }

    // 2. Early 417 + close on 1 MiB Expect: 100-continue closes client stream immediately.
    {
        let mut s = connect_unix_nofollow(&proxy_sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!(
            "POST http://127.0.0.1:{srv_port}/expect417 HTTP/1.1\r\nHost: 127.0.0.1:{srv_port}\r\nExpect: 100-continue\r\nContent-Length: 1048576\r\n\r\n"
        );
        let t0 = Instant::now();
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "417 response did not close client immediately ({:?})",
            t0.elapsed()
        );
        assert!(
            resp.starts_with("HTTP/1.1 417") && resp.ends_with("No 100-cnt"),
            "resp={resp}"
        );
    }

    unsafe {
        libc::close(life_pipe[1]);
    }
    server_thread.join().unwrap();
    assert!(!dir.exists());
}
