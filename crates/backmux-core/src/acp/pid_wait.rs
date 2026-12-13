//! Event-driven child process wait helpers (`pidfd_open`+`poll` on Linux,
//! `kqueue` `EVFILT_PROC` on macOS).

use std::io;
#[cfg(unix)]
use std::os::unix::process::ExitStatusExt;
use std::process::Child;
use std::time::{Duration, Instant};

#[cfg(unix)]
enum PidWaitOutcome {
    Ready,
    TimedOut,
    Unsupported,
}

#[cfg(target_os = "linux")]
fn wait_pid_event(pid: i32, deadline: Instant) -> PidWaitOutcome {
    let pfd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0 as libc::c_uint) }
        as libc::c_int;
    if pfd < 0 {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(libc::ESRCH) {
            PidWaitOutcome::Ready
        } else {
            PidWaitOutcome::Unsupported
        };
    }
    let mut pollfd = libc::pollfd {
        fd: pfd,
        events: libc::POLLIN,
        revents: 0,
    };
    let res = loop {
        let now = Instant::now();
        if now >= deadline {
            break PidWaitOutcome::TimedOut;
        }
        let ms = deadline
            .saturating_duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as libc::c_int;
        pollfd.revents = 0;
        let rc = unsafe { libc::poll(&mut pollfd, 1, ms.max(1)) };
        if rc > 0 {
            break PidWaitOutcome::Ready;
        }
        if rc == 0 {
            break PidWaitOutcome::TimedOut;
        }
        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        break PidWaitOutcome::Unsupported;
    };
    unsafe {
        libc::close(pfd);
    }
    res
}

#[cfg(target_os = "macos")]
fn wait_pid_event(pid: i32, deadline: Instant) -> PidWaitOutcome {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return PidWaitOutcome::Unsupported;
    }
    let ev = libc::kevent {
        ident: pid as usize,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    let mut out = ev;
    let res = loop {
        let now = Instant::now();
        if now >= deadline {
            break PidWaitOutcome::TimedOut;
        }
        let rem = deadline.saturating_duration_since(now);
        let ts = libc::timespec {
            tv_sec: rem.as_secs() as libc::time_t,
            tv_nsec: rem.subsec_nanos() as libc::c_long,
        };
        let rc = unsafe { libc::kevent(kq, &ev, 1, &mut out, 1, &ts) };
        if rc > 0 {
            break PidWaitOutcome::Ready;
        }
        if rc == 0 {
            break PidWaitOutcome::TimedOut;
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if err.raw_os_error() == Some(libc::ESRCH) {
            break PidWaitOutcome::Ready;
        }
        break PidWaitOutcome::Unsupported;
    };
    unsafe {
        libc::close(kq);
    }
    res
}

#[cfg(all(unix, not(target_os = "linux"), not(target_os = "macos")))]
fn wait_pid_event(_pid: i32, _deadline: Instant) -> PidWaitOutcome {
    PidWaitOutcome::Unsupported
}

/// Waits for `child` to exit up to `timeout` using kernel process-exit events.
/// Returns `Ok(Some(status))` if reaped before `timeout`, or `Ok(None)` when
/// `timeout` expires without killing `child`.
pub(crate) fn wait_child_exit(
    child: &mut Child,
    timeout: Duration,
) -> io::Result<Option<std::process::ExitStatus>> {
    wait_for_exit(child.id(), timeout, |block| {
        if block { child.wait().map(Some) } else { child.try_wait() }
    })
}

/// Keep the child accessible to a cancellation handler while waiting on
/// the process event. Only the callback may reap the child.
pub(crate) fn wait_for_exit(
    id: u32,
    timeout: Duration,
    mut check: impl FnMut(bool) -> io::Result<Option<std::process::ExitStatus>>,
) -> io::Result<Option<std::process::ExitStatus>> {
    if let Some(st) = check(false)? {
        return Ok(Some(st));
    }
    #[cfg(unix)]
    {
        let pid = id as i32;
        let deadline = Instant::now() + timeout;
        loop {
            match wait_pid_event(pid, deadline) {
                PidWaitOutcome::Ready => {
                    if let Some(st) = check(false)? {
                        return Ok(Some(st));
                    }
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                }
                PidWaitOutcome::TimedOut => {
                    return check(false);
                }
                PidWaitOutcome::Unsupported => {
                    let now = Instant::now();
                    if now >= deadline {
                        return check(false);
                    }
                    // Fallback only when the OS lacks pidfd_open / EVFILT_PROC support.
                    std::thread::sleep(
                        deadline
                            .saturating_duration_since(now)
                            .min(Duration::from_millis(20)),
                    );
                    if let Some(st) = check(false)? {
                        return Ok(Some(st));
                    }
                }
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = timeout;
        check(true)
    }
}

/// Waits for `child` up to `timeout`, sending `SIGKILL` only if the deadline
/// expires, and returns `(exit_code, signal)`.
pub(crate) fn wait_child_status(child: &mut Child, timeout: Duration) -> (Option<i32>, Option<i32>) {
    let decode = |st: std::process::ExitStatus| {
        #[cfg(unix)]
        let sig = st.signal();
        #[cfg(not(unix))]
        let sig = None;
        (st.code(), sig)
    };
    match wait_child_exit(child, timeout) {
        Ok(Some(st)) => decode(st),
        Ok(None) => {
            let _ = child.kill();
            match child.wait() {
                Ok(st) => decode(st),
                Err(_) => (None, Some(9)),
            }
        }
        Err(_) => (None, None),
    }
}

#[cfg(unix)]
fn decode_wait_status(status: libc::c_int) -> (Option<i32>, Option<i32>) {
    if libc::WIFEXITED(status) {
        (Some(libc::WEXITSTATUS(status)), None)
    } else if libc::WIFSIGNALED(status) {
        (None, Some(libc::WTERMSIG(status)))
    } else {
        (None, None)
    }
}

/// Waits for raw child `pid` up to `timeout`, sending `SIGKILL` only when the
/// deadline expires, and returns `(exit_code, signal)`. Unknown status (such
/// as `pid <= 0` or `ECHILD`) returns `(None, None)` instead of fabricating `0`.
#[cfg(unix)]
pub(crate) fn wait_pid_status(pid: i32, timeout: Duration) -> (Option<i32>, Option<i32>) {
    if pid <= 0 {
        return (None, None);
    }
    let mut st: libc::c_int = 0;
    let try_reap = |st: &mut libc::c_int| -> Option<(Option<i32>, Option<i32>)> {
        loop {
            let rc = unsafe { libc::waitpid(pid as libc::pid_t, st, libc::WNOHANG) };
            if rc > 0 {
                return Some(decode_wait_status(*st));
            }
            if rc == 0 {
                return None;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Some((None, None));
            }
        }
    };
    if let Some(res) = try_reap(&mut st) {
        return res;
    }
    let deadline = Instant::now() + timeout;
    loop {
        match wait_pid_event(pid, deadline) {
            PidWaitOutcome::Ready => {
                if let Some(res) = try_reap(&mut st) {
                    return res;
                }
                if Instant::now() < deadline {
                    continue;
                }
            }
            PidWaitOutcome::TimedOut => {
                if let Some(res) = try_reap(&mut st) {
                    return res;
                }
            }
            PidWaitOutcome::Unsupported => {
                let now = Instant::now();
                if now < deadline {
                    // Fallback only when the OS lacks pidfd_open / EVFILT_PROC support.
                    std::thread::sleep(
                        deadline
                            .saturating_duration_since(now)
                            .min(Duration::from_millis(20)),
                    );
                    if let Some(res) = try_reap(&mut st) {
                        return res;
                    }
                    continue;
                }
                if let Some(res) = try_reap(&mut st) {
                    return res;
                }
            }
        }
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
        loop {
            let wr = unsafe { libc::waitpid(pid as libc::pid_t, &mut st, 0) };
            if wr > 0 {
                return decode_wait_status(st);
            }
            if wr < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return (None, Some(9));
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn wait_pid_status(_pid: i32, _timeout: Duration) -> (Option<i32>, Option<i32>) {
    (None, None)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{wait_child_exit, wait_child_status, wait_pid_status};

    #[test]
    fn wait_pid_status_does_not_fabricate_zero_for_invalid_pid_or_echild() {
        assert_eq!(wait_pid_status(0, Duration::from_millis(20)), (None, None));
        assert_eq!(wait_pid_status(-1, Duration::from_millis(20)), (None, None));
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 0"])
            .spawn()
            .unwrap();
        let pid = child.id() as i32;
        let _ = child.wait().unwrap();
        // Reaped child yields ECHILD; must return unknown (None, None), never Some(0).
        assert_eq!(wait_pid_status(pid, Duration::from_millis(20)), (None, None));
    }

    #[test]
    fn wait_child_exit_reaps_fast_child_without_waiting_full_timeout() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", "exit 7"])
            .spawn()
            .unwrap();
        let start = Instant::now();
        let st = wait_child_exit(&mut child, Duration::from_secs(5))
            .unwrap()
            .expect("child should exit");
        assert_eq!(st.code(), Some(7));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn wait_child_exit_times_out_without_killing_running_child() {
        let mut child = Command::new("/bin/sleep").arg("10").spawn().unwrap();
        let st = wait_child_exit(&mut child, Duration::from_millis(60)).unwrap();
        assert!(st.is_none(), "running child should still be alive");
        assert!(child.try_wait().unwrap().is_none());
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn wait_child_status_kills_only_after_deadline() {
        let mut child = Command::new("/bin/sleep").arg("10").spawn().unwrap();
        let start = Instant::now();
        let (code, sig) = wait_child_status(&mut child, Duration::from_millis(60));
        assert!(start.elapsed() >= Duration::from_millis(50));
        assert_eq!(code, None);
        assert_eq!(sig, Some(9));
    }
}
