//! OS-native process-exit watcher for running records (zero polling).
//! Uses `kqueue` + `EVFILT_PROC` (`NOTE_EXIT`) on macOS (0 extra fds per PID)
//! and `pidfd_open` + `epoll` on Linux.

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::BTreeSet;
    use std::os::fd::RawFd;

    pub(crate) struct ProcExitWatcher {
        kq: RawFd,
        watched: BTreeSet<i32>,
    }

    impl ProcExitWatcher {
        pub fn new() -> Self {
            let kq = unsafe { libc::kqueue() };
            if kq >= 0 {
                unsafe {
                    let _ = libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC);
                }
            }
            Self {
                kq,
                watched: BTreeSet::new(),
            }
        }

        pub fn fd(&self) -> RawFd {
            self.kq
        }

        /// Synchronizes watched PIDs. Returns `true` if any newly requested PID
        /// already exited (`ESRCH`) before registration completed.
        pub fn sync_pids(&mut self, wanted: &BTreeSet<i32>) -> bool {
            if self.kq < 0 {
                return false;
            }
            let zero = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            let stale: Vec<i32> = self
                .watched
                .iter()
                .copied()
                .filter(|p| !wanted.contains(p))
                .collect();
            for pid in stale {
                let kev = libc::kevent {
                    ident: pid as usize,
                    filter: libc::EVFILT_PROC,
                    flags: libc::EV_DELETE,
                    fflags: 0,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                unsafe {
                    let _ = libc::kevent(self.kq, &kev, 1, std::ptr::null_mut(), 0, &zero);
                }
                self.watched.remove(&pid);
            }
            let mut already_exited = false;
            for &pid in wanted {
                if pid <= 1 || self.watched.contains(&pid) {
                    continue;
                }
                let kev = libc::kevent {
                    ident: pid as usize,
                    filter: libc::EVFILT_PROC,
                    flags: libc::EV_ADD | libc::EV_ONESHOT,
                    fflags: libc::NOTE_EXIT,
                    data: 0,
                    udata: std::ptr::null_mut(),
                };
                let rc = unsafe { libc::kevent(self.kq, &kev, 1, std::ptr::null_mut(), 0, &zero) };
                if rc == 0 {
                    self.watched.insert(pid);
                } else if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                    already_exited = true;
                }
            }
            already_exited
        }

        pub fn drain(&mut self) -> bool {
            if self.kq < 0 {
                return false;
            }
            let mut fired = false;
            let mut events: [libc::kevent; 16] = unsafe { std::mem::zeroed() };
            let zero = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            loop {
                let n = unsafe {
                    libc::kevent(
                        self.kq,
                        std::ptr::null(),
                        0,
                        events.as_mut_ptr(),
                        events.len() as i32,
                        &zero,
                    )
                };
                if n > 0 {
                    fired = true;
                    for ev in &events[..n as usize] {
                        self.watched.remove(&(ev.ident as i32));
                    }
                } else if n < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                } else {
                    break;
                }
            }
            fired
        }
    }

    impl Drop for ProcExitWatcher {
        fn drop(&mut self) {
            if self.kq >= 0 {
                unsafe {
                    let _ = libc::close(self.kq);
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::{BTreeMap, BTreeSet};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    const MAX_PIDFDS: usize = 64;

    pub(crate) struct ProcExitWatcher {
        epfd: RawFd,
        watched: BTreeMap<i32, OwnedFd>,
    }

    impl ProcExitWatcher {
        pub fn new() -> Self {
            let epfd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
            Self {
                epfd,
                watched: BTreeMap::new(),
            }
        }

        pub fn fd(&self) -> RawFd {
            self.epfd
        }

        pub fn sync_pids(&mut self, wanted: &BTreeSet<i32>) -> bool {
            if self.epfd < 0 {
                return false;
            }
            let stale: Vec<i32> = self
                .watched
                .keys()
                .copied()
                .filter(|p| !wanted.contains(p))
                .collect();
            for pid in stale {
                if let Some(pfd) = self.watched.remove(&pid) {
                    unsafe {
                        let _ = libc::epoll_ctl(
                            self.epfd,
                            libc::EPOLL_CTL_DEL,
                            pfd.as_raw_fd(),
                            std::ptr::null_mut(),
                        );
                    }
                }
            }
            let mut already_exited = false;
            for &pid in wanted {
                if pid <= 1 || self.watched.contains_key(&pid) || self.watched.len() >= MAX_PIDFDS {
                    continue;
                }
                let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0u32) }
                    as RawFd;
                if raw < 0 {
                    if std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
                        already_exited = true;
                    }
                    continue;
                }
                unsafe {
                    let fl = libc::fcntl(raw, libc::F_GETFD);
                    if fl >= 0 {
                        let _ = libc::fcntl(raw, libc::F_SETFD, fl | libc::FD_CLOEXEC);
                    }
                }
                let pfd = unsafe { OwnedFd::from_raw_fd(raw) };
                let mut ev = libc::epoll_event {
                    events: (libc::EPOLLIN | libc::EPOLLONESHOT) as u32,
                    u64: pid as u64,
                };
                if unsafe { libc::epoll_ctl(self.epfd, libc::EPOLL_CTL_ADD, raw, &mut ev) } == 0 {
                    self.watched.insert(pid, pfd);
                }
            }
            already_exited
        }

        pub fn drain(&mut self) -> bool {
            if self.epfd < 0 {
                return false;
            }
            let mut fired = false;
            let mut events: [libc::epoll_event; 16] = unsafe { std::mem::zeroed() };
            loop {
                let n = unsafe {
                    libc::epoll_wait(self.epfd, events.as_mut_ptr(), events.len() as i32, 0)
                };
                if n > 0 {
                    fired = true;
                    for ev in &events[..n as usize] {
                        self.watched.remove(&(ev.u64 as i32));
                    }
                } else if n < 0
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
                {
                    continue;
                } else {
                    break;
                }
            }
            fired
        }
    }

    impl Drop for ProcExitWatcher {
        fn drop(&mut self) {
            self.watched.clear();
            if self.epfd >= 0 {
                unsafe {
                    let _ = libc::close(self.epfd);
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use std::collections::BTreeSet;
    use std::os::fd::RawFd;

    pub(crate) struct ProcExitWatcher;
    impl ProcExitWatcher {
        pub fn new() -> Self {
            Self
        }
        pub fn fd(&self) -> RawFd {
            -1
        }
        pub fn sync_pids(&mut self, _: &BTreeSet<i32>) -> bool {
            false
        }
        pub fn drain(&mut self) -> bool {
            false
        }
    }
}

pub(crate) use imp::ProcExitWatcher;
