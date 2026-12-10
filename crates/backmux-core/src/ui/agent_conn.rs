//! The connection to an ACP broker's socket, `<store>/console/<id>.acp.sock`.
//!
//! A thread connects (retrying while a new broker starts), then one thread
//! reads lines into a channel and another writes the lines it is given. The
//! interface's loop only polls the channel, so it never waits on the socket.

use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::wakeup::WakeSender;
use crate::acp::sock::connect_unix_socket;

/// Something that happened on the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnEvent {
    Connected,
    Line(String),
    /// The connection could not be made, or it ended; the reason.
    Closed(String),
}

/// A connection in progress or open. Dropping it closes the socket.
pub struct Connection {
    out: Sender<String>,
    events: Receiver<ConnEvent>,
    stream: Arc<Mutex<Option<UnixStream>>>,
}

/// How often the connecting thread tries again while the socket is missing.
const RETRY: Duration = Duration::from_millis(50);

impl Connection {
    /// Starts connecting to `sock`, trying until `wait` has passed.
    pub fn open(sock: PathBuf, wait: Duration) -> Self {
        Self::open_with_wake(sock, wait, None)
    }

    /// Starts connecting to `sock`, signalling `wake` whenever an event arrives.
    pub fn open_with_wake(sock: PathBuf, wait: Duration, wake: Option<WakeSender>) -> Self {
        let (out_tx, out_rx) = mpsc::channel::<String>();
        let (ev_tx, ev_rx) = mpsc::channel::<ConnEvent>();
        let shared = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&shared);
        thread::spawn(move || {
            let notify = || {
                if let Some(w) = &wake {
                    w.wake();
                }
            };
            let deadline = Instant::now() + wait;
            let stream = loop {
                match connect_unix_socket(&sock) {
                    Ok(s) => break s,
                    Err(e) if Instant::now() >= deadline => {
                        let _ = ev_tx.send(ConnEvent::Closed(format!("cannot connect to {}: {e}", sock.display())));
                        notify();
                        return;
                    }
                    Err(_) => {
                        if broker_already_exited(&sock) {
                            let _ = ev_tx.send(ConnEvent::Closed("the broker exited while starting".to_string()));
                            notify();
                            return;
                        }
                        thread::sleep(RETRY);
                    }
                }
            };
            let (Ok(reader), Ok(writer)) = (stream.try_clone(), stream.try_clone()) else {
                let _ = ev_tx.send(ConnEvent::Closed("cannot use the socket".to_string()));
                notify();
                return;
            };
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(stream);
            let _ = ev_tx.send(ConnEvent::Connected);
            notify();
            spawn_writer(writer, out_rx);
            read_lines(reader, &ev_tx, wake.as_ref());
        });
        Self { out: out_tx, events: ev_rx, stream: shared }
    }

    /// Queues one JSON-RPC line to send.
    pub fn send(&self, line: String) {
        let _ = self.out.send(line);
    }

    /// The events that arrived since the last call, without waiting.
    pub fn poll(&self) -> Vec<ConnEvent> {
        let mut out = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(ev) => out.push(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !matches!(out.last(), Some(ConnEvent::Closed(_))) {
                        out.push(ConnEvent::Closed("the connection ended".to_string()));
                    }
                    break;
                }
            }
        }
        out
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(s) = self.stream.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn broker_already_exited(sock: &std::path::Path) -> bool {
    let Some(name) = sock.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(id) = name.strip_suffix(".acp.sock") else {
        return false;
    };
    let Some(store) = sock.parent().and_then(|p| p.parent()) else {
        return false;
    };
    let rec_path = store.join(format!("{id}.json"));
    let Ok(text) = std::fs::read_to_string(&rec_path) else {
        return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return false;
    };
    if matches!(v.get("state").and_then(|s| s.as_str()), Some("exited" | "stopped" | "failed")) {
        return true;
    }
    #[cfg(unix)]
    if let Some(pid) = v.get("pid").and_then(|p| p.as_i64()) {
        if pid > 1 {
            let dead = unsafe { libc::kill(pid as libc::pid_t, 0) } < 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if dead {
                return true;
            }
        }
    }
    false
}

fn spawn_writer(mut stream: UnixStream, lines: Receiver<String>) {
    thread::spawn(move || {
        for line in lines {
            if stream
                .write_all(line.as_bytes())
                .and_then(|_| stream.write_all(b"\n"))
                .and_then(|_| stream.flush())
                .is_err()
            {
                break;
            }
        }
    });
}

fn read_lines(stream: UnixStream, events: &Sender<ConnEvent>, wake: Option<&WakeSender>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let notify = || {
        if let Some(w) = wake {
            w.wake();
        }
    };
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                let _ = events.send(ConnEvent::Closed("the broker closed the connection".to_string()));
                notify();
                return;
            }
            Ok(_) => {
                if events.send(ConnEvent::Line(line.trim_end().to_string())).is_err() {
                    return;
                }
                notify();
            }
            Err(e) => {
                let _ = events.send(ConnEvent::Closed(e.to_string()));
                notify();
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn wait_for(conn: &Connection, want: impl Fn(&ConnEvent) -> bool) -> Vec<ConnEvent> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            seen.extend(conn.poll());
            if seen.iter().any(&want) {
                return seen;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("event not seen: {seen:?}");
    }

    #[test]
    fn connects_after_the_socket_appears_and_passes_lines_both_ways() {
        let dir = std::env::temp_dir().join(format!("bm-conn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("x.acp.sock");
        let conn = Connection::open(sock.clone(), Duration::from_secs(5));
        thread::sleep(Duration::from_millis(120));
        let listener = UnixListener::bind(&sock).unwrap();
        let (server, _) = listener.accept().unwrap();
        let mut w = server.try_clone().unwrap();
        writeln!(w, "{{\"hello\":1}}").unwrap();
        let seen = wait_for(&conn, |e| matches!(e, ConnEvent::Line(_)));
        assert_eq!(seen[0], ConnEvent::Connected);
        assert!(seen.contains(&ConnEvent::Line("{\"hello\":1}".to_string())));
        conn.send("ping".to_string());
        let mut got = String::new();
        BufReader::new(server).read_line(&mut got).unwrap();
        assert_eq!(got, "ping\n");
        drop(w);
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_a_missing_socket_after_the_wait() {
        let conn = Connection::open(PathBuf::from("/nonexistent/x.acp.sock"), Duration::from_millis(100));
        wait_for(&conn, |e| matches!(e, ConnEvent::Closed(_)));
    }
}
