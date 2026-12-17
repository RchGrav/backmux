//! The connection to an ACP broker's socket, `<store>/console/<id>.acp.sock`.
//!
//! Uses event-driven kernel watches (`inotify` + `pidfd_open` on Linux,
//! `kqueue` `EVFILT_VNODE` + `EVFILT_PROC` on macOS) to wake as soon as the
//! broker's socket appears or the broker exits, then reads lines into a
//! channel and writes queued outbound lines on a dedicated thread.

pub(crate) mod record;
#[cfg(test)]
mod tests;
mod watch;

use crate::events::{nonblocking_pipe, WakeSender};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use watch::wait_connect;

/// Something that happened on the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnEvent {
    Connected,
    Line(String),
    /// The connection could not be made, or it ended; the reason.
    Closed(String),
}

/// A connection in progress or open. Dropping it cancels any pending connect
/// wait and closes the socket.
pub struct Connection {
    out: Sender<String>,
    events: Receiver<ConnEvent>,
    stream: Arc<Mutex<Socket>>,
    stop_w: Option<OwnedFd>,
}

// Dropping the owner can race the interval between connect and publishing
// the socket. Keep the closed state and the socket under the same lock.
#[derive(Default)]
struct Socket {
    stream: Option<UnixStream>,
    closed: bool,
}

impl Socket {
    fn install(&mut self, stream: UnixStream) -> bool {
        if self.closed {
            let _ = stream.shutdown(Shutdown::Both);
            return false;
        }
        self.stream = Some(stream);
        true
    }

    fn close(&mut self) {
        self.closed = true;
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Connection {
    /// Starts connecting to `sock`, waiting up to `wait` via OS events.
    pub fn open(sock: PathBuf, wait: Duration) -> Self {
        Self::open_with_wake(sock, wait, None)
    }

    /// Starts connecting to `sock`, signalling `wake` whenever an event arrives.
    pub fn open_with_wake(sock: PathBuf, wait: Duration, wake: Option<WakeSender>) -> Self {
        Self::open_inner(sock, wait, wake, None)
    }

    #[cfg(test)]
    pub(crate) fn open_with_wake_and_armed(
        sock: PathBuf,
        wait: Duration,
        wake: Option<WakeSender>,
        armed: mpsc::SyncSender<()>,
    ) -> Self {
        Self::open_inner(sock, wait, wake, Some(armed))
    }

    fn open_inner(
        sock: PathBuf,
        wait: Duration,
        wake: Option<WakeSender>,
        armed: Option<mpsc::SyncSender<()>>,
    ) -> Self {
        let (out, out_rx) = mpsc::channel::<String>();
        let (ev_tx, events) = mpsc::sync_channel::<ConnEvent>(256);
        let mut connection = Self {
            out,
            events,
            stream: Arc::new(Mutex::new(Socket::default())),
            stop_w: None,
        };
        let slot = connection.stream.clone();
        let start = || -> std::io::Result<()> {
            let (stop_r, stop_w) = nonblocking_pipe()?;
            connection.stop_w = Some(stop_w);
            let events = ev_tx.clone();
            let signal = wake.clone();
            thread::Builder::new()
                .name("broker-reader".into())
                .spawn(move || {
                    let opened = wait_connect(&sock, wait, stop_r.as_raw_fd(), armed);
                    drop(stop_r);
                    let open = |stream: UnixStream| -> Result<(), String> {
                        let (Ok(reader), Ok(writer)) = (stream.try_clone(), stream.try_clone())
                        else {
                            return Err("Cannot duplicate the broker socket.".into());
                        };
                        if !slot
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .install(stream)
                        {
                            return Ok(());
                        }
                        spawn_writer(writer, out_rx)
                            .map_err(|e| format!("Cannot start the broker writer. {e}"))?;
                        if !deliver(&events, signal.as_ref(), ConnEvent::Connected) {
                            return Ok(());
                        }
                        read_lines(reader, &events, signal.as_ref());
                        Ok(())
                    };
                    if let Err(why) = opened.and_then(open) {
                        deliver(&events, signal.as_ref(), ConnEvent::Closed(why));
                    }
                    slot.lock().unwrap_or_else(|e| e.into_inner()).close();
                })?;
            Ok(())
        };
        if let Err(e) = start() {
            deliver(
                &ev_tx,
                wake.as_ref(),
                ConnEvent::Closed(format!("Cannot start the broker reader. {e}")),
            );
        }
        connection
    }

    /// Give the action dispatcher the event receiver and a writer for turn cancellation.
    /// The connection owner still closes the socket on drop.
    pub(crate) fn split_events(&mut self) -> (Receiver<ConnEvent>, Sender<String>) {
        (
            std::mem::replace(&mut self.events, mpsc::channel().1),
            self.out.clone(),
        )
    }

    /// Queues one JSON-RPC line to send.
    pub fn send(&self, line: String) {
        let _ = self.out.send(line);
    }

    /// Headless callers need only the socket reader's next event.
    pub(crate) fn recv(&self) -> Result<ConnEvent, mpsc::RecvError> {
        self.events.recv()
    }

    /// Waits up to `wait` for the next connection event.
    pub fn recv_timeout(&self, wait: Duration) -> Result<ConnEvent, mpsc::RecvTimeoutError> {
        self.events.recv_timeout(wait)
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
        self.stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .close();
        // Closing the writer also wakes a connect still waiting on the socket.
        self.stop_w.take();
    }
}

fn spawn_writer(mut stream: UnixStream, lines: Receiver<String>) -> std::io::Result<()> {
    thread::Builder::new()
        .name("broker-writer".into())
        .spawn(move || {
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
        })?;
    Ok(())
}

fn deliver(events: &SyncSender<ConnEvent>, wake: Option<&WakeSender>, event: ConnEvent) -> bool {
    if events.send(event).is_err() {
        return false;
    }
    if let Some(w) = wake {
        w.wake();
    }
    true
}

fn read_lines(stream: UnixStream, events: &SyncSender<ConnEvent>, wake: Option<&WakeSender>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    // The broker can add a sequence number and replay metadata to an agent packet.
    const LIMIT: usize = crate::MAX_LINE_BYTES + 64 * 1024;
    let why = loop {
        line.clear();
        let result = (&mut reader).take((LIMIT + 1) as u64).read_line(&mut line);
        if line.len() > LIMIT {
            break format!("The broker response exceeds {LIMIT} bytes.");
        }
        // Preserve a final refusal if the peer resets after sending it.
        if !line.is_empty() && !deliver(events, wake, ConnEvent::Line(line.trim_end().to_owned())) {
            return;
        }
        match result {
            Ok(0) => break "the broker closed the connection".to_string(),
            Ok(_) => {}
            Err(e) => break e.to_string(),
        }
    };
    deliver(events, wake, ConnEvent::Closed(why));
}
