//! Shared sandbox proxy policy store with event-driven reload notification.
//!
//! Each policy generation owns a non-blocking `O_CLOEXEC` wake pipe. The store
//! holds the write end; active connection loops hold `Arc<GenWake>` for the
//! read end of the generation they checked. Installing a new allow-list
//! generation drops the previous write end, delivering `POLLHUP` to every
//! connection waiting in `poll()` without timers or per-connection locks.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use crate::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::sandbox::allowlist::AllowList;

/// Fallback poll slice used only if `pipe()` fails under file-descriptor
/// exhaustion (EMFILE) so reloads still take effect.
pub const EMFILE_FALLBACK_POLL_MS: i32 = 250;

/// Read end of one generation's wake pipe; closes automatically when the last
/// connection holding this generation moves on or exits.
pub struct GenWake {
    read_fd: OwnedFd,
}

impl GenWake {
    pub fn as_raw_fd(&self) -> RawFd {
        self.read_fd.as_raw_fd()
    }
}

/// Generation number and wake handle captured atomically with a policy check.
#[derive(Clone)]
pub struct PolicySnapshot {
    pub generation: u64,
    pub wake: Option<Arc<GenWake>>,
}

impl PolicySnapshot {
    pub fn wake_fd(&self) -> RawFd {
        self.wake.as_ref().map(|w| w.as_raw_fd()).unwrap_or(-1)
    }
}

struct PolicyState {
    allowlist: AllowList,
    generation: u64,
    wake: Option<Arc<GenWake>>,
    _write_end: Option<OwnedFd>,
}

/// Thread-safe allow-list store paired with a generation counter and wake pipe.
pub struct PolicyStore {
    generation: AtomicU64,
    state: RwLock<PolicyState>,
}

fn set_cloexec_nonblock(fd: RawFd) -> io::Result<()> {
    // SAFETY: valid owned fd.
    let fd_flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if fd_flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: valid owned fd.
    let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if fl < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn make_wake_pipe() -> io::Result<(Arc<GenWake>, OwnedFd)> {
    let mut fds = [-1i32; 2];
    // SAFETY: valid 2-element array for pipe(2).
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe(2) succeeded and returned two newly opened owned descriptors.
    let rd = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let wr = unsafe { OwnedFd::from_raw_fd(fds[1]) };
    set_cloexec_nonblock(rd.as_raw_fd())?;
    set_cloexec_nonblock(wr.as_raw_fd())?;
    Ok((Arc::new(GenWake { read_fd: rd }), wr))
}

impl PolicyStore {
    pub fn new(allowlist: AllowList) -> Self {
        let (wake, write_end) = match make_wake_pipe() {
            Ok((r, w)) => (Some(r), Some(w)),
            Err(_) => (None, None),
        };
        Self {
            generation: AtomicU64::new(1),
            state: RwLock::new(PolicyState {
                allowlist,
                generation: 1,
                wake,
                _write_end: write_end,
            }),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn status(&self) -> Option<(String, usize)> {
        self.state
            .read()
            .ok()
            .map(|st| (st.allowlist.network_name().to_string(), st.allowlist.rule_count()))
    }

    /// Captures the current generation + wake pipe and checks `host` atomically
    /// against that exact generation so a subsequent `poll()` cannot miss a
    /// concurrent reload.
    pub fn check_initial(&self, host: &str) -> (PolicySnapshot, bool, bool) {
        match self.state.read() {
            Ok(st) => (
                PolicySnapshot {
                    generation: st.generation,
                    wake: st.wake.clone(),
                },
                st.allowlist.is_allowed(host),
                st.allowlist.is_exact_ip_allowed(host),
            ),
            Err(_) => (
                PolicySnapshot {
                    generation: self.generation(),
                    wake: None,
                },
                false,
                false,
            ),
        }
    }

    pub fn snapshot(&self) -> PolicySnapshot {
        match self.state.read() {
            Ok(st) => PolicySnapshot {
                generation: st.generation,
                wake: st.wake.clone(),
            },
            Err(_) => PolicySnapshot {
                generation: self.generation(),
                wake: None,
            },
        }
    }

    /// Fast-path lock-free generation check; on reload, advances `snap` to the
    /// latest generation + wake pipe and returns whether `host` is still allowed.
    pub fn recheck(&self, host: &str, snap: &mut PolicySnapshot) -> bool {
        if self.generation.load(Ordering::Acquire) == snap.generation {
            return true;
        }
        match self.state.read() {
            Ok(st) => {
                snap.generation = st.generation;
                snap.wake = st.wake.clone();
                st.allowlist.is_allowed(host)
            }
            Err(_) => false,
        }
    }

    /// Replaces the allow-list, increments generation, installs a fresh wake
    /// pipe, and drops the previous write end to wake all waiters immediately.
    pub fn reload(&self, new_list: AllowList) -> Option<u64> {
        let next_pipe = make_wake_pipe().ok();
        let (new_gen, old_wr) = {
            let mut st = self.state.write().ok()?;
            st.allowlist = new_list;
            st.generation += 1;
            let gen = st.generation;
            let (next_wake, next_wr) = match next_pipe {
                Some((r, w)) => (Some(r), Some(w)),
                None => (None, None),
            };
            st.wake = next_wake;
            let old_wr = std::mem::replace(&mut st._write_end, next_wr);
            self.generation.store(gen, Ordering::SeqCst);
            (gen, old_wr)
        };
        drop(old_wr);
        Some(new_gen)
    }
}

/// Returns exact milliseconds remaining until `last_activity + timeout`, rounded
/// up to at least 1 ms while time remains so `poll()` never spins, or `None`
/// once the deadline has elapsed.
pub fn remaining_poll_ms(last_activity: Instant, timeout: Duration) -> Option<i32> {
    let elapsed = last_activity.elapsed();
    if elapsed >= timeout {
        return None;
    }
    let rem = timeout - elapsed;
    let ms = rem.as_nanos().div_ceil(1_000_000);
    Some(ms.clamp(1, i32::MAX as u128) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn reload_wakes_polling_waiters_immediately_and_rearms_for_next_gen() {
        let store = Arc::new(PolicyStore::new(AllowList::new(
            "n1",
            &["a.example".to_string(), "b.example".to_string()],
        )));
        let (mut snap_a, ok_a, _) = store.check_initial("a.example");
        let (mut snap_b, ok_b, _) = store.check_initial("b.example");
        assert!(ok_a && ok_b);
        assert!(snap_a.wake_fd() >= 0);

        let store_bg = Arc::clone(&store);
        let t_reload = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            let t0 = Instant::now();
            let new_gen = store_bg
                .reload(AllowList::new("n2", &["a.example".to_string()]))
                .unwrap();
            assert_eq!(new_gen, 2);
            t0
        });

        let mut pfd = libc::pollfd {
            fd: snap_b.wake_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, 5000) };
        let wake_at = Instant::now();
        let reload_at = t_reload.join().unwrap();
        assert_eq!(rc, 1);
        assert!(
            wake_at.saturating_duration_since(reload_at) < Duration::from_millis(20),
            "wake pipe latency exceeded 20 ms"
        );

        // b.example revoked, a.example still allowed and gets a fresh open wake fd.
        assert!(!store.recheck("b.example", &mut snap_b));
        assert!(store.recheck("a.example", &mut snap_a));
        assert_eq!(snap_a.generation, 2);
        let mut pfd2 = libc::pollfd {
            fd: snap_a.wake_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        assert_eq!(unsafe { libc::poll(&mut pfd2, 1, 0) }, 0);
    }

    #[test]
    fn remaining_poll_ms_rounds_up_and_expires() {
        let now = Instant::now();
        let ms = remaining_poll_ms(now, Duration::from_secs(300)).unwrap();
        assert!((299_900..=300_000).contains(&ms));
        let past = now - Duration::from_millis(5);
        assert_eq!(remaining_poll_ms(past, Duration::from_millis(5)), None);
        assert_eq!(remaining_poll_ms(past, Duration::from_millis(1)), None);
    }
}
