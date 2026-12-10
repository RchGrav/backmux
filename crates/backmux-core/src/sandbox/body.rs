//! Non-blocking `poll()` HTTP/1.1 request-body forwarder (`Content-Length` and
//! `Transfer-Encoding: chunked`) with:
//! - Concurrent `upstream -> client` response relay (`Expect: 100-continue`,
//!   early `401`/`413` responses during large uploads)
//! - Immediate live cut when `disconnect` bumps the allow-list generation
//! - 5-minute idle timeout
//! - Strict RFC 9112 chunk-size & trailer validation, never forwarding trailing
//!   bytes past the declared body and never emitting a bogus mid-stream `400`.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::sandbox::http::ProxyContext;
use crate::sandbox::http_parse::is_tchar;
use crate::sandbox::policy_watch::{remaining_poll_ms, PolicySnapshot, EMFILE_FALLBACK_POLL_MS};
use crate::sandbox::relay::lingering_close_client;

const BUF_SIZE: usize = 16 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const MAX_CHUNK_LINE: usize = 4096;
const MAX_TRAILER_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFraming {
    None,
    ContentLength(u64),
    Chunked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyOutcome {
    /// Body finished cleanly; continue relaying remaining `upstream -> client`.
    Done,
    /// Connection was revoked, timed out, malformed mid-stream, or closed; stop now.
    Closed,
}

enum ChunkState {
    ReadSize,
    ReadData(u64),
    ReadDataCrlf,
    ReadTrailers(usize),
    Finished,
}

struct ChunkParser {
    state: ChunkState,
    in_buf: Vec<u8>,
    in_pos: usize,
}

impl ChunkParser {
    fn new(initial: &[u8]) -> Self {
        Self {
            state: ChunkState::ReadSize,
            in_buf: initial.to_vec(),
            in_pos: 0,
        }
    }

    fn compact(&mut self) {
        if self.in_pos > 0 {
            self.in_buf.drain(..self.in_pos);
            self.in_pos = 0;
        }
    }

    fn unread(&self) -> &[u8] {
        &self.in_buf[self.in_pos..]
    }

    /// Consumes available bytes from `in_buf` and appends validated chunk bytes
    /// to `out`. Returns `Ok(true)` when the terminal chunk+trailers finished,
    /// `Ok(false)` when more client input is needed or `out` reached `BUF_SIZE`
    /// pending bytes, or `Err(())` on invalid framing.
    fn step(&mut self, out: &mut Vec<u8>, out_off: usize) -> Result<bool, ()> {
        loop {
            if matches!(self.state, ChunkState::Finished) {
                return Ok(true);
            }
            if out.len().saturating_sub(out_off) >= BUF_SIZE {
                return Ok(false);
            }
            match self.state {
                ChunkState::Finished => return Ok(true),
                ChunkState::ReadSize => {
                    let line = match take_strict_crlf_line(&self.in_buf, &mut self.in_pos, MAX_CHUNK_LINE)? {
                        Some(l) => l,
                        None => return Ok(false),
                    };
                    let text = std::str::from_utf8(&line[..line.len() - 2]).map_err(|_| ())?;
                    // Strict RFC 9112: no leading/trailing spaces around chunk-size hex digits.
                    let size_part = text.split(';').next().unwrap_or("");
                    if size_part.is_empty() || !size_part.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return Err(());
                    }
                    let size = u64::from_str_radix(size_part, 16).map_err(|_| ())?;
                    out.extend_from_slice(&line);
                    self.state = if size == 0 {
                        ChunkState::ReadTrailers(0)
                    } else {
                        ChunkState::ReadData(size)
                    };
                }
                ChunkState::ReadData(rem) => {
                    let avail = self.unread().len();
                    if avail == 0 {
                        return Ok(false);
                    }
                    let room = BUF_SIZE.saturating_sub(out.len().saturating_sub(out_off)).max(1);
                    let take = (rem as usize).min(avail).min(room);
                    out.extend_from_slice(&self.in_buf[self.in_pos..self.in_pos + take]);
                    self.in_pos += take;
                    if (take as u64) == rem {
                        self.state = ChunkState::ReadDataCrlf;
                    } else {
                        self.state = ChunkState::ReadData(rem - take as u64);
                    }
                    if out.len().saturating_sub(out_off) >= BUF_SIZE {
                        return Ok(false);
                    }
                }
                ChunkState::ReadDataCrlf => {
                    if self.unread().len() < 2 {
                        return Ok(false);
                    }
                    if self.in_buf[self.in_pos] != b'\r' || self.in_buf[self.in_pos + 1] != b'\n' {
                        return Err(());
                    }
                    self.in_pos += 2;
                    out.extend_from_slice(b"\r\n");
                    self.state = ChunkState::ReadSize;
                }
                ChunkState::ReadTrailers(total) => {
                    let line = match take_strict_crlf_line(&self.in_buf, &mut self.in_pos, MAX_CHUNK_LINE)? {
                        Some(l) => l,
                        None => return Ok(false),
                    };
                    let next_total = total + line.len();
                    if next_total > MAX_TRAILER_BYTES {
                        return Err(());
                    }
                    if line == b"\r\n" {
                        out.extend_from_slice(&line);
                        self.state = ChunkState::Finished;
                        return Ok(true);
                    }
                    // Strict RFC 9112 trailer line: no obs-fold, valid tchar field name.
                    let text = std::str::from_utf8(&line[..line.len() - 2]).map_err(|_| ())?;
                    if text.starts_with(' ') || text.starts_with('\t') {
                        return Err(());
                    }
                    let colon = text.find(':').ok_or(())?;
                    let name = &text[..colon];
                    if name.is_empty() || !name.bytes().all(is_tchar) {
                        return Err(());
                    }
                    out.extend_from_slice(&line);
                    self.state = ChunkState::ReadTrailers(next_total);
                }
            }
        }
    }
}

/// Finds a strict CRLF-terminated line without bare `\r` or bare `\n`.
fn take_strict_crlf_line(buf: &[u8], pos: &mut usize, max_len: usize) -> Result<Option<Vec<u8>>, ()> {
    let slice = &buf[*pos..];
    for (i, &b) in slice.iter().enumerate() {
        if b == b'\n' {
            return Err(()); // bare LF
        }
        if b == b'\r' {
            if i + 1 >= slice.len() {
                return Ok(None); // wait for '\n'
            }
            if slice[i + 1] != b'\n' {
                return Err(()); // bare CR
            }
            let line = slice[..i + 2].to_vec();
            *pos += i + 2;
            return Ok(Some(line));
        }
    }
    if slice.len() >= max_len {
        return Err(());
    }
    Ok(None)
}

/// Forwards a `Content-Length` or `Transfer-Encoding: chunked` request body
/// using a non-blocking `poll()` loop that simultaneously relays `upstream -> client`
/// and cuts immediately on allow-list revocation or 5-minute idle timeout.
pub fn forward_request_body(
    client: &mut UnixStream,
    upstream: &mut TcpStream,
    leftover: &[u8],
    framing: BodyFraming,
    ctx: &ProxyContext,
    host: &str,
    policy_snap: &mut PolicySnapshot,
) -> BodyOutcome {
    if client.set_nonblocking(true).is_err() || upstream.set_nonblocking(true).is_err() {
        return BodyOutcome::Closed;
    }

    let mut c2u: Vec<u8> = Vec::with_capacity(BUF_SIZE);
    let mut c2u_off: usize = 0;
    let mut cl_rem: u64 = 0;
    let mut chunker: Option<ChunkParser> = None;
    let mut body_parsed_done = false;

    match framing {
        BodyFraming::None => return BodyOutcome::Done,
        BodyFraming::ContentLength(cl) => {
            if (leftover.len() as u64) > cl {
                return BodyOutcome::Closed;
            }
            c2u.extend_from_slice(leftover);
            cl_rem = cl - leftover.len() as u64;
            if cl_rem == 0 {
                body_parsed_done = true;
            }
        }
        BodyFraming::Chunked => {
            let mut p = ChunkParser::new(leftover);
            match p.step(&mut c2u, c2u_off) {
                Ok(true) => {
                    body_parsed_done = true;
                    // Drop any trailing bytes after terminal chunk; never forward them.
                }
                Ok(false) => chunker = Some(p),
                Err(()) => return BodyOutcome::Closed,
            }
        }
    }

    let c_fd = client.as_raw_fd();
    let u_fd = upstream.as_raw_fd();
    let mut u2c = [0u8; BUF_SIZE];
    let (mut u2c_off, mut u2c_len) = (0usize, 0usize);
    let mut u_eof = false;
    let mut u_write_closed = false;
    let mut last_activity = Instant::now();
    let mut tmp = [0u8; BUF_SIZE];

    loop {
        if !ctx.policy.recheck(host, policy_snap) {
            let _ = client.shutdown(Shutdown::Both);
            let _ = upstream.shutdown(Shutdown::Both);
            return BodyOutcome::Closed;
        }
        let Some(timeout_ms) = remaining_poll_ms(last_activity, IDLE_TIMEOUT) else {
            return BodyOutcome::Closed;
        };

        // Compact consumed prefix in `c2u` and drain any unread bytes buffered
        // in `chunker` whenever `c2u` has pending room (even if the client has
        // stopped sending).
        if c2u_off > 0 && (c2u_off >= c2u.len() || c2u.len() >= BUF_SIZE) {
            c2u.drain(..c2u_off);
            c2u_off = 0;
        }
        if !body_parsed_done && !u_write_closed && !u_eof && (c2u.len() - c2u_off) < BUF_SIZE {
            if let Some(p) = chunker.as_mut() {
                if !p.unread().is_empty() {
                    match p.step(&mut c2u, c2u_off) {
                        Ok(true) => {
                            body_parsed_done = true;
                            chunker = None;
                        }
                        Ok(false) => {}
                        Err(()) => return BodyOutcome::Closed,
                    }
                }
            }
        }

        // Upstream closed and all buffered response bytes have been flushed to client:
        // half-close and linger-drain unread upload bytes so close() does not reset
        // the client socket before it reads the early response.
        if u_eof && u2c_len == 0 {
            let _ = upstream.shutdown(Shutdown::Both);
            lingering_close_client(client);
            return BodyOutcome::Closed;
        }

        // Upload finished (or upstream stopped accepting writes) and all queued bytes flushed:
        if ((body_parsed_done && c2u_off >= c2u.len()) || u_write_closed) && u2c_len == 0 {
            return BodyOutcome::Done;
        }

        let chunker_has_room = chunker
            .as_ref()
            .map(|p| p.unread().len() < BUF_SIZE)
            .unwrap_or(true);
        let need_client_in =
            !body_parsed_done && !u_write_closed && !u_eof && (c2u.len() - c2u_off) < BUF_SIZE && chunker_has_room;
        let need_client_out = u2c_len > 0;
        let need_up_in = !u_eof && u2c_len == 0;
        let need_up_out = !u_write_closed && !u_eof && c2u_off < c2u.len();

        let mut ev_c: i16 = 0;
        if need_client_in {
            ev_c |= libc::POLLIN;
        }
        if need_client_out {
            ev_c |= libc::POLLOUT;
        }
        let mut ev_u: i16 = 0;
        if need_up_in {
            ev_u |= libc::POLLIN;
        }
        if need_up_out {
            ev_u |= libc::POLLOUT;
        }
        if ev_c == 0 && ev_u == 0 {
            return BodyOutcome::Done;
        }

        let wake_fd = policy_snap.wake_fd();
        let poll_ms = if wake_fd >= 0 {
            timeout_ms
        } else {
            timeout_ms.min(EMFILE_FALLBACK_POLL_MS)
        };
        let mut pfds = [
            libc::pollfd {
                fd: if ev_c != 0 { c_fd } else { -1 },
                events: ev_c,
                revents: 0,
            },
            libc::pollfd {
                fd: if ev_u != 0 { u_fd } else { -1 },
                events: ev_u,
                revents: 0,
            },
            libc::pollfd {
                fd: wake_fd,
                events: if wake_fd >= 0 { libc::POLLIN } else { 0 },
                revents: 0,
            },
        ];

        // SAFETY: pfds is a valid 3-element array of libc::pollfd.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 3, poll_ms) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return BodyOutcome::Closed;
        }
        if rc == 0 {
            continue;
        }
        if pfds[2].revents != 0 {
            continue;
        }

        let rev_c = pfds[0].revents;
        let rev_u = pfds[1].revents;
        if (rev_c | rev_u) & libc::POLLNVAL != 0 {
            return BodyOutcome::Closed;
        }

        // 1. Drain upstream -> client first so early 401/413/100-Continue is never lost to RST.
        if rev_u & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 && need_up_in {
            match upstream.read(&mut u2c) {
                Ok(0) => u_eof = true,
                Ok(n) => {
                    u2c_off = 0;
                    u2c_len = n;
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => u_eof = true,
            }
        }
        if rev_c & libc::POLLOUT != 0 && u2c_len > 0 {
            match client.write(&u2c[u2c_off..u2c_off + u2c_len]) {
                Ok(n) if n > 0 => {
                    u2c_off += n;
                    u2c_len -= n;
                    if u2c_len == 0 {
                        u2c_off = 0;
                    }
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                _ => return BodyOutcome::Closed,
            }
        }

        // 2. Write queued body bytes to upstream.
        if rev_u & libc::POLLOUT != 0 && need_up_out {
            match upstream.write(&c2u[c2u_off..]) {
                Ok(n) if n > 0 => {
                    c2u_off += n;
                    if c2u_off >= c2u.len() {
                        c2u.clear();
                        c2u_off = 0;
                    }
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                _ => {
                    u_write_closed = true;
                    c2u.clear();
                    c2u_off = 0;
                }
            }
        }

        // 3. Read more request body from client.
        if rev_c & (libc::POLLIN | libc::POLLHUP) != 0 && need_client_in {
            let want = match framing {
                BodyFraming::ContentLength(_) => (cl_rem as usize).min(tmp.len()),
                _ => tmp.len(),
            };
            match client.read(&mut tmp[..want]) {
                Ok(0) => return BodyOutcome::Closed,
                Ok(n) => {
                    last_activity = Instant::now();
                    if let Some(p) = chunker.as_mut() {
                        p.compact();
                        p.in_buf.extend_from_slice(&tmp[..n]);
                        match p.step(&mut c2u, c2u_off) {
                            Ok(true) => {
                                body_parsed_done = true;
                                chunker = None;
                            }
                            Ok(false) => {}
                            Err(()) => return BodyOutcome::Closed,
                        }
                    } else {
                        c2u.extend_from_slice(&tmp[..n]);
                        cl_rem -= n as u64;
                        if cl_rem == 0 {
                            body_parsed_done = true;
                        }
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return BodyOutcome::Closed,
            }
        }
    }
}

#[cfg(test)]
#[path = "body_tests.rs"]
mod tests;
