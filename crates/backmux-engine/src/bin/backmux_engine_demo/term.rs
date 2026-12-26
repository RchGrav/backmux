//! Unix raw-mode guard, `TIOCGWINSZ` query, and async-signal-safe `SIGWINCH` self-pipe.
use std::io::{self, Write};
use std::sync::atomic::{AtomicI32, Ordering};

#[cfg(unix)]
static WINCH_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

#[cfg(unix)]
extern "C" fn handle_sigwinch(_sig: libc::c_int) {
    let fd = WINCH_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = b'W';
        unsafe {
            let _ = libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
        }
    }
}

#[cfg(unix)]
pub struct WinchPipe {
    pub read_fd: i32,
    write_fd: i32,
}

#[cfg(unix)]
impl WinchPipe {
    pub fn install() -> Option<Self> {
        unsafe {
            let mut fds = [0i32; 2];
            if libc::pipe(fds.as_mut_ptr()) != 0 {
                return None;
            }
            for &fd in &fds {
                let flags = libc::fcntl(fd, libc::F_GETFL);
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
                let fd_flags = libc::fcntl(fd, libc::F_GETFD);
                libc::fcntl(fd, libc::F_SETFD, fd_flags | libc::FD_CLOEXEC);
            }
            WINCH_WRITE_FD.store(fds[1], Ordering::Relaxed);
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = handle_sigwinch as *const () as libc::sighandler_t;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(libc::SIGWINCH, &sa, std::ptr::null_mut());
            Some(Self { read_fd: fds[0], write_fd: fds[1] })
        }
    }

    pub fn drain(&self) {
        let mut buf = [0u8; 64];
        unsafe {
            while libc::read(self.read_fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) > 0 {}
        }
    }
}

#[cfg(unix)]
impl Drop for WinchPipe {
    fn drop(&mut self) {
        WINCH_WRITE_FD.store(-1, Ordering::Relaxed);
        unsafe {
            libc::signal(libc::SIGWINCH, libc::SIG_DFL);
            libc::close(self.read_fd);
            libc::close(self.write_fd);
        }
    }
}

#[cfg(unix)]
pub struct RawTermGuard {
    orig: libc::termios,
    active: bool,
}

#[cfg(unix)]
impl RawTermGuard {
    pub fn enter() -> Option<Self> {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) == 0 {
                return None;
            }
            let mut orig = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut orig) != 0 {
                return None;
            }
            let mut raw = orig;
            libc::cfmakeraw(&mut raw);
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &raw);
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1003h\x1b[?1006h\x1b[2J");
            let _ = out.flush();
            Some(Self { orig, active: true })
        }
    }
}

#[cfg(unix)]
impl Drop for RawTermGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                let mut out = io::stdout();
                let _ = out.write_all(b"\x1b[?1003l\x1b[?1006l\x1b[?25h\x1b[?1049l");
                let _ = out.flush();
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.orig);
            }
        }
    }
}

pub fn term_size() -> (usize, usize) {
    #[cfg(unix)]
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0
            && ws.ws_row > 4
            && ws.ws_col > 20
        {
            return (ws.ws_row as usize, ws.ws_col as usize);
        }
    }
    (34, 110)
}
