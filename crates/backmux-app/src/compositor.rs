//! Rust owns one session per call from attach. The console supplies a batch
//! of interests and consumes readiness after each wait. C retains the pane
//! objects, so the loop never holds a pane pointer across a bus update.
use libc::{c_char, c_int, c_void, pollfd, POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT};
use std::ptr::NonNull;

const WAIT: c_int = -1;
const DETACH: c_int = -2;
const HANDBACK: c_int = -3;

// Keep these exchange types in sync with include/backmux/app.h.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct PaneIo {
    slot: c_int,
    read_fd: c_int,
    write_fd: c_int,
    readable: bool,
    writable: bool,
}

#[repr(C)]
#[derive(Default)]
struct Wait {
    fd_count: usize,
    pane_count: usize,
    refresh: i64,
    scroll: i64,
    link: i64,
    flash: i64,
    chat: i64,
    hold: i64,
    bus: i64,
    approval: i64,
    effect: i64,
    motion: i64,
    request_pending: bool,
    requested_zone: c_int,
    zone_deadline: i64,
}

impl Wait {
    fn timeout(&self) -> c_int {
        let mut delay = (self.refresh >= 0).then_some(self.refresh);
        // These timers expire strictly after their final displayed millisecond.
        for due in [self.scroll, self.flash, self.bus, self.approval] {
            if due >= 0 && delay.is_none_or(|d| due < d) {
                delay = Some(due + 1);
            }
        }
        for due in [self.link, self.chat, self.hold, self.effect, self.motion] {
            if due >= 0 {
                delay = Some(delay.map_or(due, |d| d.min(due)));
            }
        }
        if self.requested_zone > 0 {
            let z = (self.zone_deadline - monotonic_ms()).max(0);
            delay = Some(delay.map_or(z, |d| d.min(z)));
        }
        delay.map_or(-1, |d| d.min(c_int::MAX as i64) as c_int)
    }
}

extern "C" {
    fn bm_console_open(
        out: *mut *mut c_void,
        windows: *mut c_void,
        fd_cap: *mut usize,
        pane_cap: *mut usize,
        store: *const c_void,
        chat: *const c_char,
        first: *const c_char,
        command: u8,
        rest: *const u8,
        len: usize,
    ) -> c_int;
    fn bm_console_prepare(
        console: *mut c_void,
        wait: *mut Wait,
        fds: *mut pollfd,
        panes: *mut PaneIo,
        handback: *mut c_char,
        size: usize,
    ) -> c_int;
    fn bm_console_dispatch(
        console: *mut c_void,
        wait: *mut Wait,
        fds: *mut pollfd,
        panes: *const PaneIo,
        ready: bool,
        now: i64,
        probe: bool,
    ) -> c_int;
    fn bm_console_close(console: *mut c_void, result: c_int);
    #[cfg(not(test))]
    fn bm_console_capture(console: *mut c_void) -> *mut c_void;
}

struct Session {
    console: NonNull<c_void>,
    result: c_int,
    wait: Wait,
    panes: Vec<PaneIo>,
    fds: Vec<pollfd>,
    fifo_probe_at: i64,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Open transferred the sole close obligation, even for immediate detach.
        unsafe { bm_console_close(self.console.as_ptr(), self.result) }
    }
}

fn register(fds: &mut [pollfd], panes: &[PaneIo]) -> usize {
    let mut count = 0;
    for pane in panes {
        let shared = pane.read_fd == pane.write_fd;
        fds[count] = pollfd {
            fd: pane.read_fd,
            events: if shared { POLLIN | POLLOUT } else { POLLIN },
            revents: 0,
        };
        count += 1;
        if !shared && pane.write_fd >= 0 {
            fds[count] = pollfd {
                fd: pane.write_fd,
                events: POLLOUT,
                revents: 0,
            };
            count += 1;
        }
    }
    count
}

fn collect(fds: &[pollfd], panes: &mut [PaneIo]) {
    let mut index = 0;
    for pane in panes {
        let read = fds[index].revents;
        pane.readable = read & (POLLIN | POLLHUP | POLLERR) != 0;
        if pane.write_fd >= 0 && pane.write_fd != pane.read_fd {
            index += 1;
        }
        pane.writable = pane.write_fd >= 0
            && fds[index].revents & (POLLOUT | POLLHUP | POLLERR | POLLNVAL) != 0;
        index += 1;
    }
}

fn monotonic_ms() -> i64 {
    // Use the same epoch as the C animation and bus deadlines.
    unsafe {
        let mut ts = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts);
        ts.tv_sec as i64 * 1000 + ts.tv_nsec as i64 / 1_000_000
    }
}

impl Session {
    // The caller supplies the writable handback buffer for the entire run.
    unsafe fn run(&mut self, handback: *mut c_char, size: usize) -> c_int {
        while self.result == WAIT {
            self.result = bm_console_prepare(
                self.console.as_ptr(),
                &mut self.wait,
                self.fds.as_mut_ptr(),
                self.panes.as_mut_ptr(),
                handback,
                size,
            );
            if self.result != WAIT {
                break;
            }
            let panes = &mut self.panes[..self.wait.pane_count];
            let base = self.wait.fd_count;
            let count = base + register(&mut self.fds[base..], panes);
            let timeout = self.wait.timeout();
            #[cfg(not(test))]
            let (cap_ptr, extra, timeout) = {
                let ptr = bm_console_capture(self.console.as_ptr())
                    .cast::<crate::comp_capture::CompositorCapture>();
                if ptr.is_null() {
                    (ptr, 0, timeout)
                } else {
                    let timeout = (*ptr).mouse_timeout(timeout);
                    let need = count + (*ptr).poll_fd_limit();
                    if self.fds.len() < need {
                        self.fds.resize(need, pollfd { fd: -1, events: 0, revents: 0 });
                    }
                    let n = (*ptr).register_poll(&mut self.fds[count..]);
                    (ptr, n, timeout)
                }
            };
            #[cfg(test)]
            let extra = 0usize;
            let ready = libc::poll(
                self.fds.as_mut_ptr(),
                (count + extra) as libc::nfds_t,
                timeout,
            );
            if ready < 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                self.result = 1;
                break;
            }
            let now = monotonic_ms();
            if ready > 0 {
                collect(&self.fds[base..count], panes);
            }
            // macOS poll can miss FIFO writer closure. Probe only on macOS
            // when a split-fd FIFO pane exists, without scheduling a timer.
            #[cfg(target_os = "macos")]
            let probe = {
                let has_split = panes.iter().any(|p| p.read_fd >= 0 && p.write_fd != p.read_fd);
                let due = has_split && now >= self.fifo_probe_at;
                if due {
                    self.fifo_probe_at = now + 250;
                }
                due
            };
            #[cfg(not(target_os = "macos"))]
            let probe = {
                let _ = &mut self.fifo_probe_at;
                false
            };
            self.result = bm_console_dispatch(
                self.console.as_ptr(),
                &mut self.wait,
                self.fds.as_mut_ptr(),
                panes.as_ptr(),
                ready > 0,
                now,
                probe,
            );
            #[cfg(not(test))]
            if self.result == WAIT
                && ready > 0
                && extra > 0
                && !cap_ptr.is_null()
                && (*cap_ptr).dispatch_poll(&self.fds[count..count + extra], self.console.as_ptr()) == 1
            {
                self.result = DETACH;
            }
        }
        match self.result {
            DETACH | HANDBACK => 0,
            status => status,
        }
    }
}

// The C attach client keeps the store and input buffers live until return.
// Only the two output buffers may be written through this interface.
#[no_mangle]
unsafe extern "C" fn backmux_mux_run(
    store: *const c_void,
    chat: *const c_char,
    first: *const c_char,
    command: u8,
    rest: *const u8,
    len: usize,
    handback: *mut c_char,
    size: usize,
    handed_back: *mut bool,
) -> c_int {
    *handed_back = false;
    let mut ptr = std::ptr::null_mut();
    let (mut fd_cap, mut pane_cap) = (0, 0);
    // The console borrows this table until Session::drop closes it.
    let mut windows = crate::zones::Windows::default();
    let result = bm_console_open(
        &mut ptr,
        std::ptr::addr_of_mut!(windows).cast(),
        &mut fd_cap,
        &mut pane_cap,
        store,
        chat,
        first,
        command,
        rest,
        len,
    );
    let Some(console) = NonNull::new(ptr) else {
        return result;
    };
    let mut session = Session {
        console,
        result,
        wait: Wait {
            request_pending: true,
            ..Wait::default()
        },
        panes: vec![PaneIo::default(); pane_cap],
        fds: vec![
            pollfd {
                fd: -1,
                events: 0,
                revents: 0
            };
            fd_cap + 2 * pane_cap
        ],
        fifo_probe_at: 0,
    };
    let status = session.run(handback, size);
    *handed_back = session.result == HANDBACK;
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deadline_order_and_disabled_timers() {
        let mut wait = Wait {
            refresh: 250,
            scroll: 10,
            link: -1,
            flash: -1,
            chat: -1,
            hold: -1,
            bus: -1,
            approval: -1,
            effect: -1,
            motion: -1,
            ..Wait::default()
        };
        assert_eq!(wait.timeout(), 11);
        wait.link = 10;
        assert_eq!(wait.timeout(), 10);
        wait.motion = 0;
        assert_eq!(wait.timeout(), 0);
    }

    #[test]
    fn idle_wait_blocks_without_timers_and_folds_active_deadlines() {
        let disabled = Wait {
            refresh: -1,
            scroll: -1,
            link: -1,
            flash: -1,
            chat: -1,
            hold: -1,
            bus: -1,
            approval: -1,
            effect: -1,
            motion: -1,
            ..Wait::default()
        };
        assert_eq!(disabled.timeout(), -1);
        let display = Wait { flash: 12, ..disabled };
        assert_eq!(display.timeout(), 13);
        let exact = Wait { hold: 7, ..display };
        assert_eq!(exact.timeout(), 7);
    }

    #[test]
    fn shared_socket_split_fifo_and_read_only_pane() {
        let mut panes = [
            PaneIo {
                read_fd: 3,
                write_fd: 3,
                ..PaneIo::default()
            },
            PaneIo {
                read_fd: 4,
                write_fd: 5,
                ..PaneIo::default()
            },
            PaneIo {
                read_fd: 6,
                write_fd: -1,
                ..PaneIo::default()
            },
        ];
        let mut fds = [pollfd {
            fd: -1,
            events: 0,
            revents: 0,
        }; 6];
        assert_eq!(register(&mut fds, &panes), 4);
        assert_eq!(fds[0].events, POLLIN | POLLOUT);
        assert_eq!(fds[1].events, POLLIN);
        assert_eq!(fds[2].events, POLLOUT);
        assert_eq!(fds[3].fd, 6);
        fds[0].revents = POLLOUT;
        fds[1].revents = POLLIN;
        fds[2].revents = POLLERR;
        fds[3].revents = POLLHUP;
        collect(&fds, &mut panes);
        assert!(!panes[0].readable && panes[0].writable);
        assert!(panes[1].readable && panes[1].writable);
        assert!(panes[2].readable && !panes[2].writable);
    }
}
