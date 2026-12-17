//! Connect when the socket appears, the process exits or the caller cancels.
#[cfg(target_os = "linux")]
use super::record::wait_for_record_exit_stamp;
use super::record::{describe_early_broker_exit, read_broker_record_state, BrokerRecState};
use crate::acp::sock::connect_unix_socket;
use std::{
    ffi::CString,
    io,
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::Path,
    sync::mpsc,
    time::{Duration, Instant},
};

#[cfg(unix)]
fn close_fd(fd: libc::c_int) {
    if fd >= 0 {
        unsafe {
            libc::close(fd);
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn wait_connect(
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
                    libc::pollfd {
                        fd: stop_r,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: inotify_fd,
                        events: libc::POLLIN,
                        revents: 0,
                    },
                    libc::pollfd {
                        fd: pidfd,
                        events: libc::POLLIN,
                        revents: 0,
                    },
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
                    while unsafe { libc::read(inotify_fd, drain.as_mut_ptr().cast(), drain.len()) }
                        > 0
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
pub(super) fn wait_connect(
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
                let fallback = libc::kevent {
                    fflags: libc::NOTE_EXIT,
                    ..ev
                };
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
