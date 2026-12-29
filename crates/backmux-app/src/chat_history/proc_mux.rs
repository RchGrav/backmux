//! Single-fd OS event multiplexer combining `DirWatcher` directory notifications
//! with kernel process-exit notifications (`EVFILT_PROC` on macOS, `pidfd` + `epoll`
//! on Linux) so crashed/`SIGKILL`'d agents wake the compositor with zero polling.

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::BTreeSet;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    pub(crate) struct ProcMux {
        kq: Option<OwnedFd>,
        pids: BTreeSet<i32>,
    }

    impl ProcMux {
        pub(crate) fn new(dir_fd: i32) -> Self {
            let kq = unsafe { libc::kqueue() };
            if kq < 0 {
                return Self {
                    kq: None,
                    pids: BTreeSet::new(),
                };
            }
            unsafe {
                let _ = libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC);
            }
            if dir_fd >= 0 {
                let ev = libc::kevent {
                    ident: dir_fd as usize,
                    filter: libc::EVFILT_READ,
                    flags: libc::EV_ADD | libc::EV_CLEAR,
                    fflags: 0,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                unsafe {
                    let _ = libc::kevent(kq, &ev, 1, std::ptr::null_mut(), 0, std::ptr::null());
                }
            }
            Self {
                kq: Some(unsafe { OwnedFd::from_raw_fd(kq) }),
                pids: BTreeSet::new(),
            }
        }

        pub(crate) fn fd(&self, fallback: i32) -> i32 {
            self.kq.as_ref().map_or(fallback, AsRawFd::as_raw_fd)
        }

        pub(crate) fn sync_pids(&mut self, wanted: &BTreeSet<i32>) {
            let Some(kq) = self.kq.as_ref() else { return };
            for &old in self.pids.difference(wanted) {
                let ev = libc::kevent {
                    ident: old as usize,
                    filter: libc::EVFILT_PROC,
                    flags: libc::EV_DELETE,
                    fflags: libc::NOTE_EXIT,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                unsafe {
                    let _ = libc::kevent(
                        kq.as_raw_fd(),
                        &ev,
                        1,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null(),
                    );
                }
            }
            let mut next = BTreeSet::new();
            for &pid in wanted {
                if self.pids.contains(&pid) {
                    next.insert(pid);
                    continue;
                }
                let ev = libc::kevent {
                    ident: pid as usize,
                    filter: libc::EVFILT_PROC,
                    flags: libc::EV_ADD | libc::EV_ONESHOT,
                    fflags: libc::NOTE_EXIT,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                let rc = unsafe {
                    libc::kevent(
                        kq.as_raw_fd(),
                        &ev,
                        1,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null(),
                    )
                };
                if rc == 0 {
                    next.insert(pid);
                }
            }
            self.pids = next;
        }

        pub(crate) fn drain(&mut self) -> (bool, bool) {
            let Some(kq) = self.kq.as_ref() else {
                return (false, false);
            };
            let zero = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            let mut events = [libc::kevent {
                ident: 0,
                filter: 0,
                flags: 0,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            }; 16];
            let mut dir_fired = false;
            let mut proc_fired = false;
            loop {
                let n = unsafe {
                    libc::kevent(
                        kq.as_raw_fd(),
                        std::ptr::null(),
                        0,
                        events.as_mut_ptr(),
                        events.len() as i32,
                        &zero,
                    )
                };
                if n < 0 {
                    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if n == 0 {
                    break;
                }
                for ev in &events[..n as usize] {
                    if ev.filter == libc::EVFILT_PROC {
                        proc_fired = true;
                        self.pids.remove(&(ev.ident as i32));
                    } else if ev.filter == libc::EVFILT_READ {
                        dir_fired = true;
                    }
                }
                if (n as usize) < events.len() {
                    break;
                }
            }
            (dir_fired, proc_fired)
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::{BTreeMap, BTreeSet};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    pub(crate) struct ProcMux {
        ep: Option<OwnedFd>,
        dir_fd: i32,
        pidfds: BTreeMap<i32, OwnedFd>,
    }

    impl ProcMux {
        pub(crate) fn new(dir_fd: i32) -> Self {
            let ep = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
            if ep < 0 {
                return Self {
                    ep: None,
                    dir_fd,
                    pidfds: BTreeMap::new(),
                };
            }
            if dir_fd >= 0 {
                let mut ev = libc::epoll_event {
                    events: libc::EPOLLIN as u32,
                    u64: 0,
                };
                unsafe {
                    let _ = libc::epoll_ctl(ep, libc::EPOLL_CTL_ADD, dir_fd, &mut ev);
                }
            }
            Self {
                ep: Some(unsafe { OwnedFd::from_raw_fd(ep) }),
                dir_fd,
                pidfds: BTreeMap::new(),
            }
        }

        pub(crate) fn fd(&self, fallback: i32) -> i32 {
            self.ep.as_ref().map_or(fallback, AsRawFd::as_raw_fd)
        }

        pub(crate) fn sync_pids(&mut self, wanted: &BTreeSet<i32>) {
            let Some(ep) = self.ep.as_ref() else { return };
            let stale: Vec<i32> = self
                .pidfds
                .keys()
                .copied()
                .filter(|p| !wanted.contains(p))
                .collect();
            for pid in stale {
                if let Some(pfd) = self.pidfds.remove(&pid) {
                    unsafe {
                        let _ = libc::epoll_ctl(
                            ep.as_raw_fd(),
                            libc::EPOLL_CTL_DEL,
                            pfd.as_raw_fd(),
                            std::ptr::null_mut(),
                        );
                    }
                }
            }
            for &pid in wanted {
                if self.pidfds.contains_key(&pid) || pid <= 0 {
                    continue;
                }
                let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, libc::PIDFD_NONBLOCK) };
                if raw < 0 {
                    continue;
                }
                let pfd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
                let mut ev = libc::epoll_event {
                    events: (libc::EPOLLIN | libc::EPOLLONESHOT) as u32,
                    u64: pid as u64,
                };
                if unsafe {
                    libc::epoll_ctl(ep.as_raw_fd(), libc::EPOLL_CTL_ADD, pfd.as_raw_fd(), &mut ev)
                } == 0
                {
                    self.pidfds.insert(pid, pfd);
                }
            }
        }

        pub(crate) fn drain(&mut self) -> (bool, bool) {
            let Some(ep) = self.ep.as_ref() else {
                return (false, false);
            };
            let mut events = [libc::epoll_event { events: 0, u64: 0 }; 16];
            let mut dir_fired = false;
            let mut proc_fired = false;
            loop {
                let n = unsafe {
                    libc::epoll_wait(ep.as_raw_fd(), events.as_mut_ptr(), events.len() as i32, 0)
                };
                if n < 0 {
                    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if n == 0 {
                    break;
                }
                for ev in &events[..n as usize] {
                    if ev.u64 == 0 && self.dir_fd >= 0 {
                        dir_fired = true;
                    } else if ev.u64 > 0 {
                        proc_fired = true;
                        let pid = ev.u64 as i32;
                        if let Some(pfd) = self.pidfds.remove(&pid) {
                            unsafe {
                                let _ = libc::epoll_ctl(
                                    ep.as_raw_fd(),
                                    libc::EPOLL_CTL_DEL,
                                    pfd.as_raw_fd(),
                                    std::ptr::null_mut(),
                                );
                            }
                        }
                    }
                }
                if (n as usize) < events.len() {
                    break;
                }
            }
            (dir_fired, proc_fired)
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod imp {
    use std::collections::BTreeSet;
    pub(crate) struct ProcMux;
    impl ProcMux {
        pub(crate) fn new(_: i32) -> Self {
            Self
        }
        pub(crate) fn fd(&self, fallback: i32) -> i32 {
            fallback
        }
        pub(crate) fn sync_pids(&mut self, _: &BTreeSet<i32>) {}
        pub(crate) fn drain(&mut self) -> (bool, bool) {
            (false, false)
        }
    }
}

pub(crate) use imp::ProcMux;
