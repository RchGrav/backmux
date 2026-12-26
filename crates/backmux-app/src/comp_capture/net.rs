//! Event-driven non-blocking Unix domain socket streaming and `PNSTRM02`
//! keyboard/mouse backchannel I/O for `CompositorCapture`.

use super::{bm_console_inject_input, bm_console_inject_resize, ClientConn, CompositorCapture};
use backmux::th::pinot::wire::{
    caps, decode_handshake, DnEvent, TimedFrameKind, WireFrame,
};
use backmux::th::pinot::wire_frag::WireReassembler;
use backmux::th::pinot::BEAT_NS;
use libc::{c_int, c_void, pollfd, POLLERR, POLLHUP, POLLIN, POLLOUT};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::io::AsRawFd;

impl CompositorCapture {
    pub fn poll_fd_limit(&self) -> usize {
        usize::from(self.listener.is_some()) + self.clients.len()
    }

    /// Flush coalesced beats once the current 16 Hz beat boundary elapses,
    /// returning the remaining poll timeout in milliseconds.
    pub fn mouse_timeout(&mut self, timeout: c_int) -> c_int {
        if !self.pending_beat {
            return timeout;
        }
        let Some(last) = self.last_beat else {
            return timeout;
        };
        let due_ns = self.origin_ns.saturating_add((last + 1).saturating_mul(BEAT_NS));
        let now = self.now_ns();
        if now >= due_ns {
            let target = now.saturating_sub(self.origin_ns) / BEAT_NS;
            self.commit_at(target.max(last + 1));
            return timeout;
        }
        let ms = due_ns.saturating_sub(now).div_ceil(1_000_000).min(c_int::MAX as u64) as c_int;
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
                    self.clients.push(ClientConn {
                        stream,
                        client_caps: None,
                        reasm: WireReassembler::new(),
                        scroll_up: 0,
                        next_frag_id: 1,
                        in_buf: Vec::new(),
                        out_buf: Vec::new(),
                        closed: false,
                    });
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
            if rev & (POLLIN | POLLHUP | POLLERR) == 0 {
                continue;
            }
            let mut tmp = [0u8; 4096];
            loop {
                match cli.stream.read(&mut tmp) {
                    Ok(0) => {
                        cli.closed = true;
                        break;
                    }
                    Ok(n) => {
                        cli.in_buf.extend_from_slice(&tmp[..n]);
                        if cli.in_buf.len() >= 65536 {
                            break;
                        }
                    }
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => break,
                    Err(_) => {
                        cli.closed = true;
                        break;
                    }
                }
            }
            if cli.client_caps.is_none() && cli.in_buf.len() >= 9 {
                match decode_handshake(&cli.in_buf) {
                    Ok(Some(cb)) => {
                        cli.in_buf.drain(..9);
                        cli.client_caps = Some(cb);
                        if let Some(ref core) = self.core {
                            if (cb & caps::WANT_TIMED_FRAMES) != 0 {
                                cli.queue_frame(&WireFrame::Welcome(core.welcome()));
                                cli.queue_frame(&core.timed_resync_frame(TimedFrameKind::LiveResync));
                            } else {
                                for f in core.bootstrap_frames() {
                                    cli.queue_frame(&f);
                                }
                            }
                            flush_client_out(cli);
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        cli.closed = true;
                        continue;
                    }
                }
            }
            if let Some(cb) = cli.client_caps {
                while !cli.in_buf.is_empty() && !cli.closed {
                    match WireFrame::decode(&cli.in_buf) {
                        Ok(Some((raw, used))) => {
                            cli.in_buf.drain(..used);
                            let Ok(Some(wf)) = cli.reasm.feed_frame(raw) else {
                                continue;
                            };
                            if let Some(ref mut core) = self.core {
                                let res = core.handle_client_frame(
                                    cb,
                                    &mut cli.scroll_up,
                                    wf,
                                );
                                if let Some((r, cl, _, _)) = res.resize {
                                    unsafe {
                                        bm_console_inject_resize(console, c_int::from(r), c_int::from(cl));
                                    }
                                }
                                core.input_ring.flush_with(|chunk| {
                                    let rc = unsafe {
                                        bm_console_inject_input(console, chunk.as_ptr(), chunk.len())
                                    };
                                    if rc == 1 {
                                        detach_rc = 1;
                                    }
                                    chunk.len() as isize
                                });
                            }
                        }
                        Ok(None) => break,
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
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => break,
            Err(_) => {
                cli.closed = true;
                break;
            }
        }
    }
}

pub(super) fn finish_clients(clients: &mut [ClientConn]) {
    use std::time::{Duration, Instant};
    let end = WireFrame::Event(DnEvent::ChildExit(0));
    let deadline = Instant::now() + Duration::from_millis(250);
    for cli in clients.iter_mut() {
        if cli.client_caps.is_some() && !cli.closed {
            cli.queue_frame(&end);
            flush_client_out(cli);
        }
    }
    let mut fds = Vec::with_capacity(clients.len());
    loop {
        fds.clear();
        for cli in clients.iter().filter(|c| !c.closed && !c.out_buf.is_empty()) {
            fds.push(pollfd { fd: cli.stream.as_raw_fd(), events: POLLOUT, revents: 0 });
        }
        let ms = deadline.saturating_duration_since(Instant::now()).as_millis() as c_int;
        if fds.is_empty() || ms == 0 {
            return;
        }
        let ready = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        if ready < 0 && std::io::Error::last_os_error().kind() == ErrorKind::Interrupted {
            continue;
        }
        if ready <= 0 {
            return;
        }
        for cli in clients.iter_mut().filter(|c| !c.closed && !c.out_buf.is_empty()) {
            flush_client_out(cli);
        }
    }
}
