//! Event-driven watcher for `<msg_dir>/<id>.acp.queue` changes.
//!
//! Uses `inotify` on Linux (`IN_MOVED_TO | IN_CLOSE_WRITE | IN_CREATE` on the
//! parent directory) and `kqueue` `EVFILT_VNODE` on macOS, paired with a
//! self-pipe for instant shutdown. Never polls on a timer.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::thread::{self, JoinHandle};

use crate::acp::server::BrokerEvent;

/// Handle to a running queue directory watcher. Call `stop_and_join()` on
/// broker shutdown to wake the watcher immediately and join its thread.
pub(crate) struct QueueWatcher {
    wake_w: libc::c_int,
    join: Option<JoinHandle<()>>,
}

impl QueueWatcher {
    /// Starts watching `qpath`'s parent directory for creations/renames of
    /// `qpath`'s file name and sends `BrokerEvent::QueueTick` on every match.
    /// Arms the OS watch BEFORE emitting an initial `QueueTick` so no change
    /// between arming and the first check can be missed.
    pub fn spawn(qpath: PathBuf, tx: Sender<BrokerEvent>) -> Result<Self, String> {
        let parent = qpath
            .parent()
            .ok_or_else(|| format!("queue path {} has no parent directory", qpath.display()))?
            .to_path_buf();
        if !parent.as_os_str().is_empty() && !parent.exists() {
            std::fs::create_dir_all(&parent)
                .map_err(|e| format!("create queue dir {}: {e}", parent.display()))?;
        }
        let target_name = qpath
            .file_name()
            .ok_or_else(|| format!("queue path {} has no file name", qpath.display()))?
            .as_bytes()
            .to_vec();
        let mut fds = [-1 as libc::c_int; 2];
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(format!("queue watcher pipe failed: {}", std::io::Error::last_os_error()));
        }
        for fd in fds {
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
                let fl = libc::fcntl(fd, libc::F_GETFL);
                if fl >= 0 {
                    libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
                }
            }
        }
        let (wake_r, wake_w) = (fds[0], fds[1]);
        let join = thread::spawn(move || {
            if let Err(e) = watch_loop(parent, target_name, wake_r, tx) {
                eprintln!("backmux: warning: ACP queue watcher failed: {e}");
            }
            unsafe { libc::close(wake_r) };
        });
        Ok(Self { wake_w, join: Some(join) })
    }

    pub fn stop_and_join(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if self.wake_w >= 0 {
            let b: u8 = 1;
            let _ = unsafe { libc::write(self.wake_w, &b as *const u8 as *const libc::c_void, 1) };
            unsafe { libc::close(self.wake_w) };
            self.wake_w = -1;
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for QueueWatcher {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

#[cfg(target_os = "linux")]
fn watch_loop(
    parent: PathBuf,
    target_name: Vec<u8>,
    wake_r: libc::c_int,
    tx: Sender<BrokerEvent>,
) -> Result<(), String> {
    let dir_cstr = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| format!("invalid queue dir path {}", parent.display()))?;
    let ifd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    if ifd < 0 {
        return Err(format!("inotify_init1 failed: {}", std::io::Error::last_os_error()));
    }
    let wd = unsafe {
        libc::inotify_add_watch(
            ifd,
            dir_cstr.as_ptr(),
            libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_CREATE,
        )
    };
    if wd < 0 {
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(ifd) };
        return Err(format!("inotify_add_watch {} failed: {err}", parent.display()));
    }
    // Watch is armed before checking current state so no concurrent write is missed.
    if tx.send(BrokerEvent::QueueTick).is_err() {
        unsafe { libc::close(ifd) };
        return Ok(());
    }

    let mut buf = [0u8; 4096];
    loop {
        let mut pfds = [
            libc::pollfd { fd: ifd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: wake_r, events: libc::POLLIN, revents: 0 },
        ];
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if (pfds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
            break;
        }
        if (pfds[0].revents & libc::POLLIN) != 0 {
            let mut matched = false;
            loop {
                let n = unsafe {
                    libc::read(ifd, buf.as_mut_ptr() as *mut libc::c_void, buf.len())
                };
                if n <= 0 {
                    break;
                }
                if inotify_buf_matches(&buf[..n as usize], &target_name) {
                    matched = true;
                }
            }
            if matched && tx.send(BrokerEvent::QueueTick).is_err() {
                break;
            }
        }
    }
    unsafe { libc::close(ifd) };
    Ok(())
}

#[cfg(target_os = "linux")]
fn inotify_buf_matches(buf: &[u8], target_name: &[u8]) -> bool {
    let hdr_size = std::mem::size_of::<libc::inotify_event>();
    let mut off = 0usize;
    while off + hdr_size <= buf.len() {
        let ev = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const libc::inotify_event) };
        if (ev.mask & libc::IN_Q_OVERFLOW) != 0 {
            return true;
        }
        let name_len = ev.len as usize;
        let name_start = off + hdr_size;
        let next = name_start.saturating_add(name_len);
        if next > buf.len() {
            break;
        }
        if name_len > 0 {
            let raw = &buf[name_start..next];
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            if &raw[..end] == target_name {
                return true;
            }
        }
        off = next;
    }
    false
}

#[cfg(target_os = "macos")]
fn watch_loop(
    parent: PathBuf,
    _target_name: Vec<u8>,
    wake_r: libc::c_int,
    tx: Sender<BrokerEvent>,
) -> Result<(), String> {
    let dir_cstr = CString::new(parent.as_os_str().as_bytes())
        .map_err(|_| format!("invalid queue dir path {}", parent.display()))?;
    let dir_fd = unsafe { libc::open(dir_cstr.as_ptr(), libc::O_EVTONLY | libc::O_CLOEXEC) };
    if dir_fd < 0 {
        return Err(format!("open {} for kqueue failed: {}", parent.display(), std::io::Error::last_os_error()));
    }
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        let err = std::io::Error::last_os_error();
        unsafe { libc::close(dir_fd) };
        return Err(format!("kqueue failed: {err}"));
    }
    let changes = [
        libc::kevent {
            ident: dir_fd as usize,
            filter: libc::EVFILT_VNODE,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: libc::NOTE_WRITE | libc::NOTE_RENAME | libc::NOTE_LINK,
            data: 0,
            udata: std::ptr::null_mut(),
        },
        libc::kevent {
            ident: wake_r as usize,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        },
    ];
    let rc = unsafe {
        libc::kevent(kq, changes.as_ptr(), 2, std::ptr::null_mut(), 0, std::ptr::null())
    };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        unsafe {
            libc::close(kq);
            libc::close(dir_fd);
        }
        return Err(format!("kevent registration failed: {err}"));
    }
    if tx.send(BrokerEvent::QueueTick).is_err() {
        unsafe {
            libc::close(kq);
            libc::close(dir_fd);
        }
        return Ok(());
    }
    let mut events = [libc::kevent {
        ident: 0,
        filter: 0,
        flags: 0,
        fflags: 0,
        data: 0,
        udata: std::ptr::null_mut(),
    }; 4];
    loop {
        let n = unsafe {
            libc::kevent(kq, std::ptr::null(), 0, events.as_mut_ptr(), 4, std::ptr::null())
        };
        if n < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        let mut saw_dir = false;
        for ev in &events[..n as usize] {
            if ev.ident == wake_r as usize {
                unsafe {
                    libc::close(kq);
                    libc::close(dir_fd);
                }
                return Ok(());
            }
            if ev.ident == dir_fd as usize {
                saw_dir = true;
            }
        }
        if saw_dir && tx.send(BrokerEvent::QueueTick).is_err() {
            break;
        }
    }
    unsafe {
        libc::close(kq);
        libc::close(dir_fd);
    }
    Ok(())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn watch_loop(
    _parent: PathBuf,
    _target_name: Vec<u8>,
    wake_r: libc::c_int,
    tx: Sender<BrokerEvent>,
) -> Result<(), String> {
    let _ = tx.send(BrokerEvent::QueueTick);
    let mut pfd = libc::pollfd { fd: wake_r, events: libc::POLLIN, revents: 0 };
    let _ = unsafe { libc::poll(&mut pfd, 1, -1) };
    Ok(())
}
