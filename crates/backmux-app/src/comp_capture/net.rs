//! Event-driven non-blocking Unix domain socket streaming and input backchannel I/O
//! for `CompositorCapture`, driven by `Session::run`'s `poll` loop.

use std::io::{ErrorKind, Read, Write};
use std::os::unix::io::AsRawFd;

use backmux::th::rec::stream::{
    decode_packet, encode_packet, InputEvent, MouseLink, StreamPacket, Subscriber,
};
use libc::{c_int, c_void, pollfd, POLLERR, POLLHUP, POLLIN, POLLOUT};

use super::{bm_console_inject_input, bm_console_inject_resize, ClientConn, CompositorCapture};

impl CompositorCapture {
    pub fn poll_fd_limit(&self) -> usize {
        usize::from(self.listener.is_some()) + self.clients.len()
    }

    // Publish before registering descriptors. Delivery can close a client
    // or queue bytes for POLLOUT, even when the screen is idle.
    pub fn mouse_timeout(&mut self, timeout: c_int) -> c_int {
        let Some(mut due) = self.file_rec.as_mut().and_then(|fr| fr.recorder().mouse_deadline_ns()) else {
            return timeout;
        };
        let now = self.now_ns();
        if now >= due {
            let mut fr = self.file_rec.take().unwrap();
            if fr.recorder().flush_mouse_settled(now).is_err() {
                self.file_rec = Some(fr);
                self.stop_active();
                self.mode = super::CaptureMode::Off;
                return timeout;
            }
            self.flush_and_broadcast(&mut fr);
            let next = fr.recorder().mouse_deadline_ns();
            self.file_rec = Some(fr);
            let Some(next) = next else { return timeout };
            due = next;
        }
        let ms = due.saturating_sub(now).div_ceil(1_000_000).min(c_int::MAX as u64) as c_int;
        if timeout < 0 { ms } else { timeout.min(ms) }
    }

    pub fn register_poll(&self, fds: &mut [pollfd]) -> usize {
        let mut n = 0;
        if let Some(ref l) = self.listener {
            fds[n] = pollfd { fd: l.as_raw_fd(), events: POLLIN, revents: 0 };
            n += 1;
        }
        for cli in &self.clients {
            let mut ev = POLLIN;
            if !cli.out_buf.is_empty() {
                ev |= POLLOUT;
            }
            fds[n] = pollfd { fd: cli.stream.as_raw_fd(), events: ev, revents: 0 };
            n += 1;
        }
        n
    }

    pub fn dispatch_poll(&mut self, fds: &[pollfd], console: *mut c_void) -> c_int {
        let mut idx = 0;
        if let Some(ref l) = self.listener {
            if idx < fds.len() && (fds[idx].revents & POLLIN) != 0 {
                while let Ok((stream, _)) = l.accept() {
                    let _ = stream.set_nonblocking(true);
                    let mut sub = Subscriber::new();
                    let mut out_buf = Vec::new();
                    if let Some(ref mut fr) = self.file_rec {
                        if let Ok(h) = encode_packet(&self.host.hello(fr.recorder()), None) {
                            out_buf.extend_from_slice(&h);
                        }
                        if let Ok(b) = encode_packet(&self.host.bootstrap(fr.recorder(), &mut sub), None) {
                            out_buf.extend_from_slice(&b);
                        }
                    }
                    let mut conn = ClientConn {
                        stream,
                        sub,
                        mouse_link: MouseLink::new(),
                        in_buf: Vec::new(),
                        out_buf,
                        readonly: true,
                        closed: false,
                    };
                    flush_client_out(&mut conn);
                    if !conn.closed {
                        self.clients.push(conn);
                    }
                }
            }
            idx += 1;
        }

        let mut detach_rc = 0;
        let client_slots = fds.len().saturating_sub(idx).min(self.clients.len());
        for c_i in 0..client_slots {
            let rev = fds[idx + c_i].revents;
            let cli = &mut self.clients[c_i];
            if rev & POLLOUT != 0 {
                flush_client_out(cli);
            }
            if rev & (POLLIN | POLLHUP | POLLERR) != 0 {
                let mut tmp = [0u8; 4096];
                loop {
                    match cli.stream.read(&mut tmp) {
                        Ok(0) => {
                            cli.closed = true;
                            break;
                        }
                        Ok(n) => {
                            cli.in_buf.extend_from_slice(&tmp[..n]);
                            // Parse a bounded batch before returning to poll. A
                            // continuously writing peer cannot starve painting.
                            if cli.in_buf.len() >= 65536 { break; }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => break,
                        Err(_) => {
                            cli.closed = true;
                            break;
                        }
                    }
                }
                while cli.in_buf.len() >= 12 {
                    match decode_packet(&cli.in_buf) {
                        Ok((pkt, used)) => {
                            cli.in_buf.drain(..used);
                            match pkt {
                                StreamPacket::ClientHello(ch) => {
                                    cli.readonly = ch.readonly;
                                }
                                StreamPacket::Ping(ts) => {
                                    if let Ok(w) = encode_packet(&StreamPacket::Pong(ts), None) {
                                        cli.out_buf.extend_from_slice(&w);
                                        flush_client_out(cli);
                                    }
                                }
                                StreamPacket::Input(ev) if !cli.readonly => match ev {
                                    InputEvent::Resize { rows, cols } => unsafe {
                                        bm_console_inject_resize(console, c_int::from(rows), c_int::from(cols));
                                    },
                                    other => {
                                        let vt = match cli.mouse_link.accept_input(&other) {
                                            Ok(Some((_, vt))) => vt,
                                            Ok(None) => other.to_vt_bytes(true),
                                            Err(_) => {
                                                cli.closed = true;
                                                break;
                                            }
                                        };
                                        if !vt.is_empty() {
                                            let rc = unsafe {
                                                bm_console_inject_input(console, vt.as_ptr(), vt.len())
                                            };
                                            if rc == 1 {
                                                detach_rc = 1;
                                            }
                                        }
                                    }
                                },
                                _ => {}
                            }
                        }
                        Err(backmux::th::Error::Eof) => break,
                        Err(_) => {
                            cli.closed = true;
                            break;
                        }
                    }
                }
            }
        }
        self.clients.retain(|c| !c.closed);
        detach_rc
    }
}

pub(super) fn flush_client_out(cli: &mut ClientConn) {
    while !cli.out_buf.is_empty() {
        match cli.stream.write(&cli.out_buf) {
            Ok(0) => {
                cli.closed = true;
                break;
            }
            Ok(n) => {
                cli.out_buf.drain(..n);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::Interrupted => break,
            Err(_) => {
                cli.closed = true;
                break;
            }
        }
    }
}

/// Queue End behind the final seal. Bound the wait for all slow peers together
/// so a stalled subscriber cannot prevent the console from closing.
pub(super) fn finish_clients(clients: &mut [ClientConn], now: u64) {
    use std::time::{Duration, Instant};
    let Ok(end) = encode_packet(&StreamPacket::End { end_ns: now, exit_code: 0 }, None) else {
        return;
    };
    let deadline = Instant::now() + Duration::from_millis(250);
    for cli in clients.iter_mut() {
        cli.out_buf.extend_from_slice(&end);
        flush_client_out(cli);
    }
    let mut fds = Vec::with_capacity(clients.len());
    loop {
        fds.clear();
        for cli in clients.iter().filter(|c| !c.closed && !c.out_buf.is_empty()) {
            fds.push(pollfd { fd: cli.stream.as_raw_fd(), events: POLLOUT, revents: 0 });
        }
        let ms = deadline.saturating_duration_since(Instant::now()).as_millis() as c_int;
        if fds.is_empty() || ms == 0 { return; }
        // SAFETY: poll borrows the initialized descriptors for this call only.
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        if ready < 0 && std::io::Error::last_os_error().kind() == ErrorKind::Interrupted { continue; }
        if ready <= 0 { return; }
        for cli in clients.iter_mut().filter(|c| !c.closed && !c.out_buf.is_empty()) {
            flush_client_out(cli);
        }
    }
}
