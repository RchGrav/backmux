//! Readiness for in-process consumers. A byte means a source may have
//! changed. Read the source's state after draining the notification.
mod directory;
pub(crate) use directory::DirWatcher;
use std::{
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    sync::Arc,
};

pub(crate) fn nonblocking_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::FromRawFd;
        let mut fds = [-1; 2];
        // SAFETY: pipe2 initializes two independently owned descriptors on success.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let (rx, tx) = io::pipe()?;
        for fd in [rx.as_raw_fd(), tx.as_raw_fd()] {
            // SAFETY: both ends are still private and owned by this function.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Ok((rx.into(), tx.into()))
    }
}

#[derive(Debug)]
struct Pipe {
    rx: OwnedFd,
    tx: OwnedFd,
}

/// A worker may finish after its listener exits. Keep the read end alive
/// until the last sender is gone so a late write cannot raise SIGPIPE.
#[derive(Debug, Clone)]
pub struct WakeSender(Arc<Pipe>);

impl WakeSender {
    pub fn wake(&self) {
        loop {
            // SAFETY: the pipe is nonblocking and the byte lives through write.
            let n = unsafe { libc::write(self.0.tx.as_raw_fd(), b"w".as_ptr().cast(), 1) };
            // A full pipe already has a pending wake.
            if n >= 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return;
            }
        }
    }

    pub(crate) fn clone_writer(&self) -> io::Result<OwnedFd> {
        self.0.tx.try_clone()
    }
}

/// One reader for a group of event producers. Register its borrowed
/// descriptor with an event loop, then drain before inspecting each source.
#[derive(Debug)]
pub struct Notification(Arc<Pipe>);

impl Notification {
    pub fn new() -> io::Result<Self> {
        let (rx, tx) = nonblocking_pipe()?;
        Ok(Self(Arc::new(Pipe { rx, tx })))
    }

    pub fn sender(&self) -> WakeSender {
        WakeSender(self.0.clone())
    }

    /// Block on this notification or the nearest caller deadline.
    /// Readiness stays set until the caller drains the pipe.
    pub fn wait_until(&self, deadline: Option<std::time::Instant>) -> io::Result<()> {
        self.wait_with(None, deadline)
    }

    pub(crate) fn wait_with(
        &self,
        directory: Option<&DirWatcher>,
        deadline: Option<std::time::Instant>,
    ) -> io::Result<()> {
        let mut fds = [
            self.as_fd().as_raw_fd(),
            directory.map_or(-1, DirWatcher::fd),
        ]
        .map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        loop {
            let timeout = if let Some(end) = deadline {
                let remaining = end.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Ok(());
                }
                remaining
                    .as_nanos()
                    .div_ceil(1_000_000)
                    .min(i32::MAX as u128) as i32
            } else {
                -1
            };
            // Both sources remain borrowed while poll runs. A negative fd is ignored.
            let result = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if result > 0 {
                if fds[1].revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                    return Err(io::Error::other("Directory watch failed."));
                }
                return Ok(());
            }
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }

    pub fn drain(&self) {
        let mut buf = [0u8; 4096];
        loop {
            // SAFETY: the read end is nonblocking and buf is writable.
            let n =
                unsafe { libc::read(self.0.rx.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 || n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
    }
}

impl AsFd for Notification {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.rx.as_fd()
    }
}

impl std::task::Wake for WakeSender {
    fn wake(self: Arc<Self>) {
        WakeSender::wake(&self);
    }

    fn wake_by_ref(self: &Arc<Self>) {
        WakeSender::wake(self);
    }
}
