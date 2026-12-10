//! Single-threaded non-blocking `poll()` bidirectional relay with:
//! - Idle timeout (5 minutes)
//! - Instant live termination when the allow-list generation changes and the
//!   target host is no longer permitted (e.g. `backmux network disconnect`).

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::sandbox::http::ProxyContext;

const BUF_SIZE: usize = 16 * 1024;
const IDLE_TIMEOUT: Duration = Duration::from_secs(300);
const POLL_SLICE_MS: i32 = 250;

/// Relays bytes between `client` (Unix) and `upstream` (TCP) until both sides
/// reach EOF, `IDLE_TIMEOUT` elapses, or an allow-list reload revokes `host`.
pub fn relay_with_policy(
    mut client: UnixStream,
    mut upstream: TcpStream,
    ctx: &ProxyContext,
    host: &str,
    mut cur_gen: u64,
    allow_client_reads: bool,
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
    let mut u_shut_wr = false;
    if c_eof {
        let _ = upstream.shutdown(Shutdown::Write);
        u_shut_wr = true;
    }

    let mut last_activity = Instant::now();

    loop {
        // Check live reload revocation on every wakeup.
        let latest_gen = ctx.generation.load(Ordering::Acquire);
        if latest_gen != cur_gen {
            cur_gen = latest_gen;
            let still_allowed = ctx
                .allowlist
                .read()
                .map(|al| al.is_allowed(host))
                .unwrap_or(false);
            if !still_allowed {
                let _ = client.shutdown(Shutdown::Both);
                let _ = upstream.shutdown(Shutdown::Both);
                return;
            }
        }
        if last_activity.elapsed() >= IDLE_TIMEOUT {
            return;
        }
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

        let mut pfds = [
            libc::pollfd {
                fd: c_fd,
                events: ev_c,
                revents: 0,
            },
            libc::pollfd {
                fd: u_fd,
                events: ev_u,
                revents: 0,
            },
        ];

        // SAFETY: pfds is a valid 2-element array of libc::pollfd.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, POLL_SLICE_MS) };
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

        let rev_c = pfds[0].revents;
        let rev_u = pfds[1].revents;
        if (rev_c | rev_u) & (libc::POLLERR | libc::POLLNVAL) != 0 {
            return;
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
        if rev_u & (libc::POLLIN | libc::POLLHUP) != 0 && !u_eof && u2c_len == 0 {
            match upstream.read(&mut u2c) {
                Ok(0) => u_eof = true,
                Ok(n) => {
                    u2c_off = 0;
                    u2c_len = n;
                    last_activity = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }

        if c_eof && c2u_len == 0 && !u_shut_wr {
            let _ = upstream.shutdown(Shutdown::Write);
            u_shut_wr = true;
        }
        if u_eof && u2c_len == 0 && !c_shut_wr {
            let _ = client.shutdown(Shutdown::Write);
            c_shut_wr = true;
        }
    }
}
