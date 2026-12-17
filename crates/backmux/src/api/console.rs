//! Transport for a new local console in the server's execution environment.
//! An existing console has its own endpoint. Its type can differ from this probe.
use serde_json::{json, Value};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConsoleProbe {
    Unix,
    FifoRequested,
    SocketsDenied(i32),
    Failed(i32),
}

impl ConsoleProbe {
    pub fn inspect() -> Self {
        if std::env::var_os("BACKMUX_CONSOLE_TRANSPORT").as_deref() == Some("fifo".as_ref()) {
            return Self::FifoRequested;
        }
        Self::from_probe(probe())
    }

    fn from_probe(result: io::Result<()>) -> Self {
        match result {
            Ok(()) => Self::Unix,
            Err(e) => match e.raw_os_error().unwrap_or(libc::EIO) {
                code @ (libc::EPERM | libc::EACCES | libc::EAFNOSUPPORT) => {
                    Self::SocketsDenied(code)
                }
                code => Self::Failed(code),
            },
        }
    }

    pub fn uses_fifo(self) -> bool {
        matches!(self, Self::FifoRequested | Self::SocketsDenied(_))
    }

    pub(super) fn report(self) -> Value {
        match self {
            Self::Unix => json!({"transport":"unix","reason":"socket_available"}),
            Self::FifoRequested => json!({"transport":"fifo","reason":"fifo_requested"}),
            Self::SocketsDenied(code) => {
                json!({"transport":"fifo","reason":"socket_denied","errno":code})
            }
            Self::Failed(code) => json!({"transport":null,"reason":"probe_failed","errno":code}),
        }
    }
}

fn probe() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = libc::SOCK_STREAM;
    let fd = unsafe { libc::socket(libc::AF_UNIX, flags, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let _socket = unsafe { OwnedFd::from_raw_fd(fd) };
    #[cfg(target_os = "linux")]
    {
        // Kernel filters can permit socket() while denying bind() or listen().
        // Autobind chooses an abstract address per socket, even for concurrent callers.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        addr.sun_family = libc::AF_UNIX as _;
        let len = std::mem::offset_of!(libc::sockaddr_un, sun_path);
        let ptr = std::ptr::addr_of!(addr).cast();
        if unsafe { libc::bind(fd, ptr, len as _) } != 0 || unsafe { libc::listen(fd, 1) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_socket_denials_select_the_fallback_automatically() {
        let failure = |errno| ConsoleProbe::from_probe(Err(io::Error::from_raw_os_error(errno)));
        for code in [libc::EACCES, libc::EPERM, libc::EAFNOSUPPORT] {
            assert!(failure(code).uses_fifo());
            assert_eq!(failure(code).report()["errno"], code);
        }
        for code in [libc::EMFILE, libc::EADDRINUSE] {
            assert!(!failure(code).uses_fifo());
            assert!(failure(code).report()["transport"].is_null());
        }
        assert!(ConsoleProbe::FifoRequested.uses_fifo());
        assert!(!ConsoleProbe::from_probe(Ok(())).uses_fifo());
    }
}
