use super::*;
use crate::events::Notification;
use std::os::fd::AsFd;
use std::os::unix::net::UnixListener;
use std::time::Instant;

fn wait_for(
    conn: &Connection,
    wake: &Notification,
    want: impl Fn(&ConnEvent) -> bool,
) -> Vec<ConnEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = Vec::new();
    loop {
        seen.extend(conn.poll());
        if seen.iter().any(&want) {
            return seen;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        assert!(!rem.is_zero(), "event not seen: {seen:?}");
        let mut fd = libc::pollfd {
            fd: wake.as_fd().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = rem.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: the borrowed descriptor lives until the end of the wait.
        let n = unsafe { libc::poll(&mut fd, 1, timeout) };
        if n < 0 {
            assert_eq!(
                std::io::Error::last_os_error().kind(),
                std::io::ErrorKind::Interrupted
            );
        }
        wake.drain();
    }
}

#[test]
fn connects_via_fs_event_after_the_socket_appears_and_passes_lines_both_ways() {
    let dir = std::env::temp_dir().join(format!("bm-conn-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let console = dir.join("console");
    std::fs::create_dir_all(&console).unwrap();
    let sock = console.join("a00000000001.acp.sock");
    let staging = console.join(".a00000000001.acp.sock.new");
    let wake = Notification::new().unwrap();
    let conn =
        Connection::open_with_wake(sock.clone(), Duration::from_secs(5), Some(wake.sender()));
    // Match `sock.rs::bind_unix_socket`: bind + listen on temp name, then rename into place.
    let sock_b = sock.clone();
    let server_th = thread::spawn(move || {
        let listener = UnixListener::bind(&staging).unwrap();
        std::fs::rename(&staging, &sock_b).unwrap();
        let (server, _) = listener.accept().unwrap();
        let mut w = server.try_clone().unwrap();
        writeln!(w, "{{\"hello\":1}}").unwrap();
        let mut got = String::new();
        BufReader::new(server).read_line(&mut got).unwrap();
        got
    });
    let seen = wait_for(&conn, &wake, |e| matches!(e, ConnEvent::Line(_)));
    assert_eq!(seen[0], ConnEvent::Connected);
    assert!(seen.contains(&ConnEvent::Line("{\"hello\":1}".to_string())));
    conn.send("ping".to_string());
    assert_eq!(server_th.join().unwrap(), "ping\n");
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn broker_exit_fails_immediately_via_pidfd_without_waiting_full_deadline() {
    let dir = std::env::temp_dir().join(format!("bm-conn-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let console = dir.join("console");
    std::fs::create_dir_all(&console).unwrap();
    // Spawn a short-lived child so pidfd_open watches a real PID that exits immediately.
    let mut child = std::process::Command::new("/bin/sh")
        .args(["-c", "exit 0"])
        .spawn()
        .unwrap();
    let pid = child.id();
    let id = "a00000000002";
    std::fs::write(dir.join(format!("{id}.json")), format!("{{\"pid\":{pid}}}")).unwrap();
    let _ = child.wait();
    let sock = console.join(format!("{id}.acp.sock"));
    let wake = Notification::new().unwrap();
    let t0 = Instant::now();
    let conn = Connection::open_with_wake(sock, Duration::from_secs(10), Some(wake.sender()));
    let seen = wait_for(&conn, &wake, |e| matches!(e, ConnEvent::Closed(_)));
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "expected immediate wake on broker exit, took {:?}: {seen:?}",
        t0.elapsed()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reports_a_missing_socket_after_the_wait() {
    let wake = Notification::new().unwrap();
    let conn = Connection::open_with_wake(
        PathBuf::from("/nonexistent/x.acp.sock"),
        Duration::from_millis(80),
        Some(wake.sender()),
    );
    wait_for(&conn, &wake, |e| matches!(e, ConnEvent::Closed(_)));
}

#[test]
fn cancellation_between_connect_and_socket_publication_does_not_strand_the_reader() {
    let mut slot = Socket::default();
    let (a, mut b) = UnixStream::pair().unwrap();
    // The reader and writer already have their own descriptors at publication.
    let _reader = a.try_clone().unwrap();
    slot.close();
    assert!(!slot.install(a));
    b.set_nonblocking(true).unwrap();
    assert_eq!(b.read(&mut [0]).unwrap(), 0);
}

#[test]
fn dropping_a_connection_wakes_an_armed_wait_without_a_socket() {
    let temp = tempfile::tempdir().unwrap();
    let (tx, rx) = mpsc::sync_channel(1);
    let mut conn = Connection::open_with_wake_and_armed(
        temp.path().join("test.acp.sock"),
        Duration::from_secs(60),
        None,
        tx,
    );
    rx.recv_timeout(Duration::from_secs(3)).unwrap();
    let (events, _) = conn.split_events();
    drop(conn);
    assert!(matches!(events.recv_timeout(Duration::from_secs(3)),
        Ok(ConnEvent::Closed(reason)) if reason.contains("cancel")));
}
