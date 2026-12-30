//! Event-driven child process exit wait helpers (`pidfd_open`+`poll` on Linux,
//! `kqueue` `EVFILT_PROC` on macOS).
use std::io;
#[cfg(feature = "ai")]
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

/// Wait for an arbitrary Unix PID (need not be a direct child) to exit using
/// kernel exit notifications (`pidfd_open`+`poll` on Linux, `EVFILT_PROC` on macOS).
#[cfg(all(unix, feature = "web"))]
pub(crate) fn wait_pid_exit(pid: u32, timeout: Duration) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return true;
    }
    let alive = |p: u32| -> bool {
        let rc = unsafe { libc::kill(p as libc::pid_t, 0) };
        rc == 0 || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    };
    wait_for_pid_poll(pid, timeout, |_| Ok((!alive(pid)).then_some(())))
        .ok()
        .flatten()
        .is_some()
}

#[cfg(feature = "ai")]
pub(crate) fn wait_child_exit(
    child: &mut Child,
    timeout: Duration,
) -> io::Result<Option<std::process::ExitStatus>> {
    wait_for_exit(child.id(), timeout, |block| {
        if block {
            child.wait().map(Some)
        } else {
            child.try_wait()
        }
    })
}

pub(crate) fn wait_for_exit(
    id: u32,
    timeout: Duration,
    check: impl FnMut(bool) -> io::Result<Option<std::process::ExitStatus>>,
) -> io::Result<Option<std::process::ExitStatus>> {
    wait_for_pid_poll(id, timeout, check)
}

fn wait_for_pid_poll<T>(
    id: u32,
    timeout: Duration,
    mut check: impl FnMut(bool) -> io::Result<Option<T>>,
) -> io::Result<Option<T>> {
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
                PidWaitOutcome::TimedOut => return check(false),
                PidWaitOutcome::Unsupported => {
                    let now = Instant::now();
                    if now >= deadline {
                        return check(false);
                    }
                    // Fallback only when the OS lacks pidfd_open / EVFILT_PROC.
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

/// Wait for `child` using kernel exit + `CancelPipe` events, killing on cancel/timeout.
pub fn wait_child_cancellable(
    mut child: std::process::Child,
    cancel: &crate::util::cancel::CancelPipe,
    deadline: Instant,
    label: &str,
) -> Result<(std::process::ExitStatus, Vec<u8>, Vec<u8>), String> {
    use std::io::Read;
    let out_h = child.stdout.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
    });
    let err_h = child.stderr.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
    });
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{label} cancelled"));
        }
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{label} timed out"));
                }
                let _ = cancel.wait(deadline.saturating_duration_since(now).min(Duration::from_millis(50)));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} failed: {e}"));
            }
        }
    };
    let stdout = out_h.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr = err_h.and_then(|h| h.join().ok()).unwrap_or_default();
    Ok((status, stdout, stderr))
}
