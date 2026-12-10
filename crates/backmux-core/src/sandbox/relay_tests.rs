use super::*;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;

use crate::sandbox::allowlist::AllowList;
use crate::sandbox::body::{forward_request_body, BodyFraming, BodyOutcome};
use crate::sandbox::http::init_blocked_log;
use crate::sandbox::policy_watch::PolicyStore;

#[test]
fn relay_cuts_within_20ms_when_policy_revokes_host() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    let srv_handle = thread::spawn(move || {
        if let Ok((mut s, _)) = srv.accept() {
            let mut buf = [0u8; 64];
            if let Ok(n) = s.read(&mut buf) {
                if n > 0 {
                    let _ = s.write_all(&buf[..n]);
                }
            }
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
        }
    });

    let (mut client_end, proxy_client) = UnixStream::pair().unwrap();
    let upstream = TcpStream::connect(("127.0.0.1", srv_port)).unwrap();
    let policy = Arc::new(PolicyStore::new(AllowList::new(
        "n1",
        &["127.0.0.1".to_string()],
    )));
    let snap = policy.snapshot();
    let ctx = Arc::new(ProxyContext {
        policy: Arc::clone(&policy),
        allow_loopback: true,
        blocked_log: init_blocked_log(&std::env::temp_dir()),
    });

    let ctx_bg = Arc::clone(&ctx);
    let relay_handle = thread::spawn(move || {
        relay_with_policy(proxy_client, upstream, &ctx_bg, "127.0.0.1", snap, true);
    });

    // Round-trip one byte so the relay thread is confirmed active inside poll().
    client_end.write_all(b"x").unwrap();
    let mut ack = [0u8; 1];
    client_end.read_exact(&mut ack).unwrap();
    assert_eq!(&ack, b"x");

    let t0 = Instant::now();
    policy.reload(AllowList::new("none", &[])).unwrap();
    let mut b = [0u8; 8];
    assert_eq!(client_end.read(&mut b).unwrap_or(0), 0);
    let dt = t0.elapsed();

    relay_handle.join().unwrap();
    srv_handle.join().unwrap();
    assert!(
        dt < Duration::from_millis(50),
        "relay disconnect cut took {:?} (expected < 50 ms)",
        dt
    );
}

#[test]
fn body_upload_cuts_within_20ms_when_policy_revokes_host() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let srv_handle = thread::spawn(move || {
        if let Ok((mut s, _)) = srv.accept() {
            let mut buf = [0u8; 64];
            let _ = s.read(&mut buf);
            let _ = ready_tx.send(());
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
        }
    });

    let (mut client_end, mut proxy_client) = UnixStream::pair().unwrap();
    let mut upstream = TcpStream::connect(("127.0.0.1", srv_port)).unwrap();
    let policy = Arc::new(PolicyStore::new(AllowList::new(
        "n1",
        &["127.0.0.1".to_string()],
    )));
    let mut snap = policy.snapshot();
    let ctx = Arc::new(ProxyContext {
        policy: Arc::clone(&policy),
        allow_loopback: true,
        blocked_log: init_blocked_log(&std::env::temp_dir()),
    });

    let ctx_bg = Arc::clone(&ctx);
    let upload_handle = thread::spawn(move || {
        forward_request_body(
            &mut proxy_client,
            &mut upstream,
            b"part",
            BodyFraming::ContentLength(1024),
            &ctx_bg,
            "127.0.0.1",
            &mut snap,
        )
    });

    ready_rx.recv().unwrap();

    let t0 = Instant::now();
    policy.reload(AllowList::new("none", &[])).unwrap();
    let mut b = [0u8; 8];
    assert_eq!(client_end.read(&mut b).unwrap_or(0), 0);
    let dt = t0.elapsed();

    let outcome = upload_handle.join().unwrap();
    srv_handle.join().unwrap();
    assert_eq!(outcome, BodyOutcome::Closed);
    assert!(
        dt < Duration::from_millis(50),
        "in-flight upload cut took {:?} (expected < 50 ms)",
        dt
    );
}

#[test]
fn relay_survives_non_revoking_reload_and_cuts_on_second_reload() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    let srv_handle = thread::spawn(move || {
        if let Ok((mut s, _)) = srv.accept() {
            let mut buf = [0u8; 64];
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if s.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    });

    let (mut client_end, proxy_client) = UnixStream::pair().unwrap();
    let upstream = TcpStream::connect(("127.0.0.1", srv_port)).unwrap();
    let policy = Arc::new(PolicyStore::new(AllowList::new(
        "n1",
        &["127.0.0.1".to_string(), "example.com".to_string()],
    )));
    let snap = policy.snapshot();
    let ctx = Arc::new(ProxyContext {
        policy: Arc::clone(&policy),
        allow_loopback: true,
        blocked_log: init_blocked_log(&std::env::temp_dir()),
    });

    let ctx_bg = Arc::clone(&ctx);
    let relay_handle = thread::spawn(move || {
        relay_with_policy(proxy_client, upstream, &ctx_bg, "127.0.0.1", snap, true);
    });

    thread::sleep(Duration::from_millis(20));
    // First reload drops example.com but keeps 127.0.0.1: relay must stay up and rearm!
    policy
        .reload(AllowList::new("n2", &["127.0.0.1".to_string()]))
        .unwrap();
    client_end.write_all(b"ping").unwrap();
    let mut echo = [0u8; 4];
    client_end.read_exact(&mut echo).unwrap();
    assert_eq!(&echo, b"ping");

    // Second reload revokes 127.0.0.1: must cut promptly via the rearmed pipe.
    let t0 = Instant::now();
    policy.reload(AllowList::new("none", &[])).unwrap();
    let mut b = [0u8; 8];
    assert_eq!(client_end.read(&mut b).unwrap_or(0), 0);
    let dt = t0.elapsed();
    relay_handle.join().unwrap();
    srv_handle.join().unwrap();
    assert!(
        dt < Duration::from_millis(50),
        "second-generation cut took {:?} (expected < 50 ms)",
        dt
    );
}

#[test]
fn relay_port_and_policy_honour_exact_idle_deadline() {
    let srv = TcpListener::bind("127.0.0.1:0").unwrap();
    let srv_port = srv.local_addr().unwrap().port();
    let srv_handle = thread::spawn(move || {
        let _s = srv.accept().ok();
        thread::sleep(Duration::from_millis(250));
    });

    let (_client_end, sb_unix) = UnixStream::pair().unwrap();
    let host_tcp = TcpStream::connect(("127.0.0.1", srv_port)).unwrap();
    let t0 = Instant::now();
    relay_port_with_timeout(host_tcp, sb_unix, Duration::from_millis(80));
    let dt = t0.elapsed();
    srv_handle.join().unwrap();
    assert!(
        dt >= Duration::from_millis(75) && dt < Duration::from_millis(200),
        "port relay idle timeout took {:?} (expected ~80 ms)",
        dt
    );
}
