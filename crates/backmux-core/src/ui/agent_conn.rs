//! The connection to an ACP broker's socket, `<store>/console/<id>.acp.sock`.
//!
//! Uses event-driven kernel watches (`inotify` + `pidfd_open` on Linux,
//! `kqueue` `EVFILT_VNODE` + `EVFILT_PROC` on macOS) to wake as soon as the
//! broker's socket appears or the broker exits, then reads lines into a
//! channel and writes queued outbound lines on a dedicated thread.

use std::ffi::CString;
use std::io::{self, BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::agent_conn_rec::{
    describe_early_broker_exit, read_broker_record_state, BrokerRecState,
};
#[cfg(target_os = "linux")]
use super::agent_conn_rec::wait_for_record_exit_stamp;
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

/// A connection in progress or open. Dropping it cancels any pending connect
/// wait and closes the socket.
pub struct Connection {
    out: Sender<String>,
    events: Receiver<ConnEvent>,
    stream: Arc<Mutex<Option<UnixStream>>>,
    #[cfg(unix)]
    stop_w: Option<libc::c_int>,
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
        let (out_tx, out_rx) = mpsc::channel::<String>();
        let (ev_tx, ev_rx) = mpsc::channel::<ConnEvent>();
        let shared = Arc::new(Mutex::new(None));
        let slot = Arc::clone(&shared);
        #[cfg(unix)]
        let (stop_r, stop_w) = make_stop_pipe();
        thread::spawn(move || {
            let notify = || {
                if let Some(w) = &wake {
                    w.wake();
                }
            };
            let stream = match wait_connect(&sock, wait, stop_r, armed) {
                Ok(s) => s,
                Err(why) => {
                    close_fd(stop_r);
                    let _ = ev_tx.send(ConnEvent::Closed(why));
                    notify();
                    return;
                }
            };
            close_fd(stop_r);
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
        Self {
            out: out_tx,
            events: ev_rx,
            stream: shared,
            #[cfg(unix)]
            stop_w: (stop_w >= 0).then_some(stop_w),
        }
    }

    /// Give the MCP dispatcher the event receiver and a writer for turn cancellation.
    /// The connection owner still closes the socket on drop.
    pub(crate) fn split_events(&mut self) -> (Receiver<ConnEvent>,Sender<String>) {
        (std::mem::replace(&mut self.events,mpsc::channel().1),self.out.clone())
    }

    /// Queues one JSON-RPC line to send.
    pub fn send(&self, line: String) {
        let _ = self.out.send(line);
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
        #[cfg(unix)]
        if let Some(w) = self.stop_w.take() {
            // Closing the write end signals POLLHUP/EV_EOF if wait_connect is still
            // running, without risking SIGPIPE when stop_r has already closed.
            unsafe {
                libc::close(w);
            }
        }
        if let Some(s) = self.stream.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

#[cfg(unix)]
fn close_fd(fd: libc::c_int) {
    if fd >= 0 {
        unsafe {
            libc::close(fd);
        }
    }
}

#[cfg(unix)]
fn make_stop_pipe() -> (libc::c_int, libc::c_int) {
    let mut fds = [-1 as libc::c_int; 2];
    #[cfg(target_os = "linux")]
    {
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return (-1, -1);
        }
        (fds[0], fds[1])
    }
    #[cfg(not(target_os = "linux"))]
    {
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return (-1, -1);
        }
        for fd in fds {
            unsafe {
                let fl = libc::fcntl(fd, libc::F_GETFL);
                let _ = libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
                let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }
        }
        (fds[0], fds[1])
    }
}

#[cfg(target_os = "linux")]
fn wait_connect(
    sock: &Path,
    wait: Duration,
    stop_r: libc::c_int,
    armed: Option<mpsc::SyncSender<()>>,
) -> Result<UnixStream, String> {
    let deadline = Instant::now() + wait;
    let inotify_fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if inotify_fd >= 0 {
        if let Some(parent) = sock.parent() {
            if let Ok(cpath) = CString::new(parent.as_os_str().as_bytes()) {
                unsafe {
                    libc::inotify_add_watch(
                        inotify_fd,
                        cpath.as_ptr(),
                        libc::IN_CREATE | libc::IN_MOVED_TO | libc::IN_ATTRIB,
                    );
                }
            }
        }
    }
    let mut pidfd: libc::c_int = -1;
    match read_broker_record_state(sock) {
        BrokerRecState::Exited(why) => {
            close_fd(inotify_fd);
            return connect_unix_socket(sock).map_err(|_| why);
        }
        BrokerRecState::Running(pid) => {
            let fd = unsafe {
                libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0 as libc::c_uint)
            } as libc::c_int;
            if fd >= 0 {
                pidfd = fd;
            } else if io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                close_fd(inotify_fd);
                wait_for_record_exit_stamp(sock, Duration::from_millis(200));
                return connect_unix_socket(sock)
                    .map_err(|_| describe_early_broker_exit(sock, None));
            }
        }
        BrokerRecState::Unknown => {}
    }
    if let Some(tx) = armed {
        let _ = tx.try_send(());
    }

    let res = loop {
        match connect_unix_socket(sock) {
            Ok(s) => break Ok(s),
            Err(e) => {
                let now = Instant::now();
                if now >= deadline {
                    break Err(format!("cannot connect to {}: {e}", sock.display()));
                }
                let rem = deadline.saturating_duration_since(now);
                let rem_ms = rem.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
                let mut pfds = [
                    libc::pollfd { fd: stop_r, events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: inotify_fd, events: libc::POLLIN, revents: 0 },
                    libc::pollfd { fd: pidfd, events: libc::POLLIN, revents: 0 },
                ];
                let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 3, rem_ms) };
                if rc < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break Err(format!("cannot connect to {}: {e}", sock.display()));
                }
                if pfds[0].revents != 0 {
                    break Err("connection cancelled".to_string());
                }
                if (pfds[2].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
                    wait_for_record_exit_stamp(sock, Duration::from_millis(200));
                    break connect_unix_socket(sock)
                        .map_err(|_| describe_early_broker_exit(sock, None));
                }
                if (pfds[1].revents & libc::POLLIN) != 0 {
                    let mut drain = [0u8; 1024];
                    while unsafe {
                        libc::read(inotify_fd, drain.as_mut_ptr().cast(), drain.len())
                    } > 0
                    {}
                }
                if rc == 0 {
                    break connect_unix_socket(sock)
                        .map_err(|err| format!("cannot connect to {}: {err}", sock.display()));
                }
            }
        }
    };
    close_fd(inotify_fd);
    close_fd(pidfd);
    res
}

#[cfg(target_os = "macos")]
fn wait_connect(
    sock: &Path,
    wait: Duration,
    stop_r: libc::c_int,
    armed: Option<mpsc::SyncSender<()>>,
) -> Result<UnixStream, String> {
    let deadline = Instant::now() + wait;
    let kq = unsafe { libc::kqueue() };
    let mut dir_fd: libc::c_int = -1;
    if kq >= 0 {
        if stop_r >= 0 {
            let ev = libc::kevent {
                ident: stop_r as usize,
                filter: libc::EVFILT_READ,
                flags: libc::EV_ADD,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        }
        if let Some(parent) = sock.parent() {
            if let Ok(cpath) = CString::new(parent.as_os_str().as_bytes()) {
                dir_fd = unsafe { libc::open(cpath.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) };
                if dir_fd >= 0 {
                    let ev = libc::kevent {
                        ident: dir_fd as usize,
                        filter: libc::EVFILT_VNODE,
                        flags: libc::EV_ADD | libc::EV_CLEAR,
                        fflags: libc::NOTE_WRITE | libc::NOTE_RENAME | libc::NOTE_EXTEND,
                        data: 0,
                        udata: std::ptr::null_mut(),
                    };
                    unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
                }
            }
        }
    }
    match read_broker_record_state(sock) {
        BrokerRecState::Exited(why) => {
            close_fd(dir_fd);
            close_fd(kq);
            return connect_unix_socket(sock).map_err(|_| why);
        }
        BrokerRecState::Running(pid) if kq >= 0 => {
            let ev = libc::kevent {
                ident: pid as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_ADD | libc::EV_ONESHOT,
                fflags: libc::NOTE_EXIT | libc::NOTE_EXITSTATUS,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            if unsafe { libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::ESRCH) {
                    close_fd(dir_fd);
                    close_fd(kq);
                    return connect_unix_socket(sock)
                        .map_err(|_| describe_early_broker_exit(sock, None));
                }
                // NOTE_EXITSTATUS can fail (e.g. EPERM) when the broker is not
                // our direct child; retry with NOTE_EXIT alone before failing.
                let fallback = libc::kevent { fflags: libc::NOTE_EXIT, ..ev };
                if unsafe {
                    libc::kevent(kq, &fallback, 1, std::ptr::null_mut(), 0, std::ptr::null())
                } < 0
                {
                    let ferr = io::Error::last_os_error();
                    close_fd(dir_fd);
                    close_fd(kq);
                    if ferr.raw_os_error() == Some(libc::ESRCH) {
                        return connect_unix_socket(sock)
                            .map_err(|_| describe_early_broker_exit(sock, None));
                    }
                    return Err(format!("cannot watch broker process {pid}: {ferr}"));
                }
            }
        }
        _ => {}
    }
    if let Some(tx) = armed {
        let _ = tx.try_send(());
    }

    let res = loop {
        match connect_unix_socket(sock) {
            Ok(s) => break Ok(s),
            Err(e) => {
                let now = Instant::now();
                if now >= deadline || kq < 0 {
                    break Err(format!("cannot connect to {}: {e}", sock.display()));
                }
                let rem = deadline.saturating_duration_since(now);
                let ts = libc::timespec {
                    tv_sec: rem.as_secs() as libc::time_t,
                    tv_nsec: rem.subsec_nanos() as libc::c_long,
                };
                let mut out: libc::kevent = unsafe { std::mem::zeroed() };
                let rc = unsafe { libc::kevent(kq, std::ptr::null(), 0, &mut out, 1, &ts) };
                if rc < 0 {
                    if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    break Err(format!("cannot connect to {}: {e}", sock.display()));
                }
                if rc == 0 {
                    break connect_unix_socket(sock)
                        .map_err(|err| format!("cannot connect to {}: {err}", sock.display()));
                }
                if out.filter == libc::EVFILT_READ && out.ident == stop_r as usize {
                    break Err("connection cancelled".to_string());
                }
                if out.filter == libc::EVFILT_PROC {
                    let st = ((out.fflags & libc::NOTE_EXITSTATUS) != 0).then_some(out.data as i32);
                    break connect_unix_socket(sock)
                        .map_err(|_| describe_early_broker_exit(sock, st));
                }
            }
        }
    };
    close_fd(dir_fd);
    close_fd(kq);
    res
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
                // Deliver any bytes already read into the line/buffer before
                // reporting the connection error so a refusal is never lost.
                if !line.trim().is_empty() {
                    let _ = events.send(ConnEvent::Line(line.trim_end().to_string()));
                    notify();
                }
                let _ = events.send(ConnEvent::Closed(e.to_string()));
                notify();
                return;
            }
        }
    }
}
#[cfg(test)]
#[path = "agent_conn_tests.rs"]
mod tests;
