//! Single-threaded non-blocking `poll()` bidirectional relays with:
//! - Idle timeout (5 minutes)
//! - Instant live termination when the allow-list generation changes and the
//!   target host is no longer permitted (e.g. `backmux network disconnect`).

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::sandbox::http::ProxyContext;
use crate::sandbox::policy_watch::{remaining_poll_ms, PolicySnapshot, EMFILE_FALLBACK_POLL_MS};

const BUF_SIZE: usize = 16 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const LINGER_TIMEOUT: Duration = Duration::from_secs(2);
const LINGER_MAX_BYTES: usize = 4 * 1024 * 1024;

/// RFC 9112 §9.6 lingering close on the client socket: half-close the write
/// side so the client observes EOF after an early response, then drain unread
/// incoming upload bytes via `poll()` until client EOF, error, drain cap, or
/// deadline so `close()` does not trigger `ECONNRESET` / TCP `RST` while the
/// response is still unread.
pub fn lingering_close_client(client: &mut UnixStream) {
    let _ = client.shutdown(Shutdown::Write);
    if client.set_nonblocking(true).is_err() {
        return;
    }
    let fd = client.as_raw_fd();
    let deadline = Instant::now() + LINGER_TIMEOUT;
    let mut drained: usize = 0;
    let mut sink = [0u8; BUF_SIZE];

    while drained < LINGER_MAX_BYTES {
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            break;
        }
        let timeout_ms = rem.as_millis().min(i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: pfd is a valid single-element libc::pollfd.
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if rc == 0 {
            break;
        }
        if pfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
            break;
        }
        if pfd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
            match client.read(&mut sink) {
                Ok(0) => break,
                Ok(n) => drained = drained.saturating_add(n),
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    }
}

/// Relays bytes between `client` (Unix) and `upstream` (TCP) until both sides
/// reach EOF, `IDLE_TIMEOUT` elapses, or an allow-list reload revokes `host`.
///
/// When `allow_client_reads` is `false` (plain HTTP after the request + body
/// have been completely forwarded), upstream is NOT half-closed so origin
/// servers (such as Cloudflare) do not treat client EOF as an aborted request.
pub fn relay_with_policy(
    client: UnixStream,
    upstream: TcpStream,
    ctx: &ProxyContext,
    host: &str,
    policy_snap: PolicySnapshot,
    allow_client_reads: bool,
) {
    relay_with_policy_timeout(
        client,
        upstream,
        ctx,
        host,
        policy_snap,
        allow_client_reads,
        IDLE_TIMEOUT,
    );
}

pub(crate) fn relay_with_policy_timeout(
    mut client: UnixStream,
    mut upstream: TcpStream,
    ctx: &ProxyContext,
    host: &str,
    mut policy_snap: PolicySnapshot,
    allow_client_reads: bool,
    idle_timeout: Duration,
) {
    if client.set_nonblocking(true).is_err() || upstream.set_nonblocking(true).is_err() {
        return;
    }
    let c_fd = client.as_raw_fd();
    let u_fd = upstream.as_raw_fd();

    let mut c2u = [0u8; BUF_SIZE];
    let mut u2c = [0u8; BUF_SIZE];
    let (mut c2u_off, mut c2u_len) = (0usize, 0usize);
    let (mut u2c_off, mut u2c_len) = (0usize, 0usize);
    let mut c_eof = !allow_client_reads;
    let mut u_eof = false;
    let mut c_shut_wr = false;
    let mut u_shut_wr = !allow_client_reads;

    let mut last_activity = Instant::now();

    loop {
        if !ctx.policy.recheck(host, &mut policy_snap) {
            let _ = client.shutdown(Shutdown::Both);
            let _ = upstream.shutdown(Shutdown::Both);
            return;
        }
        let Some(timeout_ms) = remaining_poll_ms(last_activity, idle_timeout) else {
            return;
        };
        if c_shut_wr && u_shut_wr {
            return;
        }

        let mut ev_c: i16 = 0;
        let mut ev_u: i16 = 0;
        if !c_eof && c2u_len == 0 {
            ev_c |= libc::POLLIN;
        }
        if u2c_len > 0 {
            ev_c |= libc::POLLOUT;
        }
        if !u_eof && u2c_len == 0 {
            ev_u |= libc::POLLIN;
        }
        if c2u_len > 0 {
            ev_u |= libc::POLLOUT;
        }

        if ev_c == 0 && ev_u == 0 {
            return;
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
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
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
            return;
        }
        if rev_c & libc::POLLERR != 0 && (rev_c & libc::POLLIN) == 0 && u2c_len == 0 {
            return;
        }
        if rev_u & libc::POLLERR != 0 && (rev_u & libc::POLLIN) == 0 && c2u_len == 0 && u2c_len == 0 {
            u_eof = true;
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
                _ => return,
            }
        }
        if rev_u & libc::POLLOUT != 0 && c2u_len > 0 {
            match upstream.write(&c2u[c2u_off..c2u_off + c2u_len]) {
                Ok(n) if n > 0 => {
                    c2u_off += n;
                    c2u_len -= n;
                    if c2u_len == 0 {
                        c2u_off = 0;
                    }
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
        if rev_c & (libc::POLLIN | libc::POLLHUP) != 0 && !c_eof && c2u_len == 0 {
            match client.read(&mut c2u) {
                Ok(0) => c_eof = true,
                Ok(n) => {
                    c2u_off = 0;
                    c2u_len = n;
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
        if rev_u & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 && !u_eof && u2c_len == 0 {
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

        if allow_client_reads && c_eof && c2u_len == 0 && !u_shut_wr {
            let _ = upstream.shutdown(Shutdown::Write);
            u_shut_wr = true;
        }
        if u_eof && u2c_len == 0 && !c_shut_wr {
            if !allow_client_reads {
                let _ = upstream.shutdown(Shutdown::Both);
                lingering_close_client(&mut client);
                return;
            }
            let _ = client.shutdown(Shutdown::Write);
            c_shut_wr = true;
        }
    }
}

/// Single-threaded non-blocking relay for `-p` published-port connections with
/// the same 5-minute idle timeout.
pub fn relay_port_with_idle_timeout(host_tcp: TcpStream, sb_unix: UnixStream) {
    relay_port_with_timeout(host_tcp, sb_unix, IDLE_TIMEOUT);
}

pub(crate) fn relay_port_with_timeout(
    mut host_tcp: TcpStream,
    mut sb_unix: UnixStream,
    idle_timeout: Duration,
) {
    if host_tcp.set_nonblocking(true).is_err() || sb_unix.set_nonblocking(true).is_err() {
        return;
    }
    let t_fd = host_tcp.as_raw_fd();
    let u_fd = sb_unix.as_raw_fd();
    let mut t2u = [0u8; BUF_SIZE];
    let mut u2t = [0u8; BUF_SIZE];
    let (mut t2u_off, mut t2u_len) = (0usize, 0usize);
    let (mut u2t_off, mut u2t_len) = (0usize, 0usize);
    let (mut t_eof, mut u_eof) = (false, false);
    let (mut t_shut_wr, mut u_shut_wr) = (false, false);
    let mut last_activity = Instant::now();

    loop {
        if t_shut_wr && u_shut_wr {
            return;
        }
        let Some(timeout_ms) = remaining_poll_ms(last_activity, idle_timeout) else {
            return;
        };
        let mut ev_t: i16 = 0;
        let mut ev_u: i16 = 0;
        if !t_eof && t2u_len == 0 {
            ev_t |= libc::POLLIN;
        }
        if u2t_len > 0 {
            ev_t |= libc::POLLOUT;
        }
        if !u_eof && u2t_len == 0 {
            ev_u |= libc::POLLIN;
        }
        if t2u_len > 0 {
            ev_u |= libc::POLLOUT;
        }
        if ev_t == 0 && ev_u == 0 {
            return;
        }
        let mut pfds = [
            libc::pollfd { fd: if ev_t != 0 { t_fd } else { -1 }, events: ev_t, revents: 0 },
            libc::pollfd { fd: if ev_u != 0 { u_fd } else { -1 }, events: ev_u, revents: 0 },
        ];
        // SAFETY: pfds is a valid 2-element array of libc::pollfd.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, timeout_ms) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if rc == 0 {
            continue;
        }
        if (pfds[0].revents | pfds[1].revents) & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return;
        }
        if pfds[0].revents & libc::POLLOUT != 0 && u2t_len > 0 {
            match host_tcp.write(&u2t[u2t_off..u2t_off + u2t_len]) {
                Ok(n) if n > 0 => {
                    u2t_off += n;
                    u2t_len -= n;
                    if u2t_len == 0 { u2t_off = 0; }
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
        if pfds[1].revents & libc::POLLOUT != 0 && t2u_len > 0 {
            match sb_unix.write(&t2u[t2u_off..t2u_off + t2u_len]) {
                Ok(n) if n > 0 => {
                    t2u_off += n;
                    t2u_len -= n;
                    if t2u_len == 0 { t2u_off = 0; }
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
        if pfds[0].revents & (libc::POLLIN | libc::POLLHUP) != 0 && !t_eof && t2u_len == 0 {
            match host_tcp.read(&mut t2u) {
                Ok(0) => t_eof = true,
                Ok(n) => { t2u_off = 0; t2u_len = n; last_activity = Instant::now(); }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
        if pfds[1].revents & (libc::POLLIN | libc::POLLHUP) != 0 && !u_eof && u2t_len == 0 {
            match sb_unix.read(&mut u2t) {
                Ok(0) => u_eof = true,
                Ok(n) => { u2t_off = 0; u2t_len = n; last_activity = Instant::now(); }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
        if t_eof && t2u_len == 0 && !u_shut_wr {
            let _ = sb_unix.shutdown(Shutdown::Write);
            u_shut_wr = true;
        }
        if u_eof && u2t_len == 0 && !t_shut_wr {
            let _ = host_tcp.shutdown(Shutdown::Write);
            t_shut_wr = true;
        }
    }
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
