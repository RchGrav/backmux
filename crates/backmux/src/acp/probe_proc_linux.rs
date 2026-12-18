//! Linux isolated probe supervisor (`PR_SET_PDEATHSIG(SIGTERM)` +
//! `PR_SET_CHILD_SUBREAPER`) so probe process groups and reparented `setsid()`
//! descendants are swept on timeout, cancel, or parent exit.

use std::collections::BTreeMap;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::acp::probe_io::pipe_cloexec;

static SUP_STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sup_signal(_sig: libc::c_int) {
    SUP_STOP.store(true, Ordering::Relaxed);
}

pub struct ProbeProcess {
    sup_pid: libc::pid_t,
    stop_fd: RawFd,
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        if self.stop_fd >= 0 {
            unsafe {
                libc::close(self.stop_fd);
            }
            self.stop_fd = -1;
        }
        if self.sup_pid > 0 {
            let mut status: libc::c_int = 0;
            loop {
                let rc = unsafe { libc::waitpid(self.sup_pid, &mut status, 0) };
                if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break;
            }
            self.sup_pid = -1;
        }
    }
}

fn resolve_executable(program: &str, path_override: Option<&OsStr>) -> io::Result<PathBuf> {
    let p = Path::new(program);
    if program.contains('/') {
        if std::fs::metadata(p)?.is_dir() {
            return Err(io::Error::from_raw_os_error(libc::EACCES));
        }
        return Ok(p.to_path_buf());
    }
    let path_env = path_override
        .map(OsStr::to_os_string)
        .unwrap_or_else(|| std::env::var_os("PATH").unwrap_or_default());
    for dir in std::env::split_paths(&path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let cand = dir.join(program);
        if std::fs::metadata(&cand).is_ok_and(|m| m.is_file()) {
            let c = CString::new(cand.as_os_str().as_bytes())
                .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
            if unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0 {
                return Ok(cand);
            }
        }
    }
    Err(io::Error::from_raw_os_error(libc::ENOENT))
}

fn build_envp(provider:bool, overrides: &[(String, String)]) -> io::Result<(Vec<CString>, Option<OsString>)> {
    let mut map: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    map.retain(|name,_| !provider || !name.to_str().is_some_and(crate::acp::provider_setup::private_env));
    let mut path_override = None;
    for (k, v) in overrides {
        if k == "PATH" {
            path_override = Some(OsString::from(v));
        }
        map.insert(OsString::from(k), OsString::from(v));
    }
    let mut out = Vec::with_capacity(map.len());
    for (k, v) in map {
        let mut bytes = Vec::with_capacity(k.len() + 1 + v.len());
        bytes.extend_from_slice(k.as_bytes());
        bytes.push(b'=');
        bytes.extend_from_slice(v.as_bytes());
        out.push(CString::new(bytes).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?);
    }
    Ok((out, path_override))
}

fn write_errno_and_exit(err_fd: RawFd, code: i32) -> ! {
    let e = unsafe { *libc::__errno_location() };
    let bytes = e.to_ne_bytes();
    unsafe {
        let _ = libc::write(err_fd, bytes.as_ptr().cast(), bytes.len());
        libc::_exit(code);
    }
}

fn fmt_children_path(pid: libc::pid_t, buf: &mut [u8; 64]) -> *const libc::c_char {
    let mut n = 0usize;
    let mut push_bytes = |s: &[u8]| {
        for &b in s {
            if n + 1 < buf.len() {
                buf[n] = b;
                n += 1;
            }
        }
    };
    let push_pid = |mut v: u64, out: &mut dyn FnMut(&[u8])| {
        let mut digits = [0u8; 20];
        let mut k = 0usize;
        if v == 0 {
            digits[0] = b'0';
            k = 1;
        } else {
            while v > 0 {
                digits[k] = b'0' + (v % 10) as u8;
                v /= 10;
                k += 1;
            }
            digits[..k].reverse();
        }
        out(&digits[..k]);
    };
    push_bytes(b"/proc/");
    push_pid(pid as u64, &mut push_bytes);
    push_bytes(b"/task/");
    push_pid(pid as u64, &mut push_bytes);
    push_bytes(b"/children");
    buf[n] = 0;
    buf.as_ptr().cast()
}

/// Async-signal-safe: kills every direct child of `sup_pid` (including any
/// reparented `setsid()` grandchildren). Returns `None` when `/proc/.../children`
/// is unavailable so the supervisor never blocks forever waiting on unkilled children.
unsafe fn kill_direct_children(sup_pid: libc::pid_t) -> Option<usize> {
    let mut path_buf = [0u8; 64];
    let path = fmt_children_path(sup_pid, &mut path_buf);
    let fd = libc::open(path, libc::O_RDONLY | libc::O_CLOEXEC);
    if fd < 0 {
        return None;
    }
    let mut data = [0u8; 4096];
    let n = libc::read(fd, data.as_mut_ptr().cast(), data.len());
    libc::close(fd);
    if n < 0 {
        return None;
    }
    let mut killed = 0usize;
    let mut cur: i64 = 0;
    let mut in_num = false;
    let mut kill_one = |val: i64| {
        if val > 1 && val <= i32::MAX as i64 {
            let p = val as libc::pid_t;
            libc::kill(-p, libc::SIGKILL);
            libc::kill(p, libc::SIGKILL);
            killed += 1;
        }
    };
    for &b in &data[..n as usize] {
        if b.is_ascii_digit() {
            cur = cur.saturating_mul(10).saturating_add((b - b'0') as i64);
            in_num = true;
        } else if in_num {
            kill_one(cur);
            cur = 0;
            in_num = false;
        }
    }
    if in_num {
        kill_one(cur);
    }
    Some(killed)
}

unsafe fn install_sup_signal(sig: libc::c_int) {
    let mut sa: libc::sigaction = std::mem::zeroed();
    sa.sa_sigaction = on_sup_signal as *const () as usize;
    libc::sigemptyset(&mut sa.sa_mask);
    sa.sa_flags = 0; // No SA_RESTART so poll()/waitpid() wake immediately.
    libc::sigaction(sig, &sa, std::ptr::null_mut());
}

/// Async-signal-safe supervisor main: waits for `stop_fd` EOF or `SIGTERM`
/// (parent exit via `PR_SET_PDEATHSIG`), then kills and reaps the probe and
/// all reparented descendants without ever blocking on a missing `/proc` file.
unsafe fn run_supervisor(sup_pid: libc::pid_t, child_pid: libc::pid_t, stop_fd: RawFd) -> ! {
    let mut pfd = libc::pollfd {
        fd: stop_fd,
        events: libc::POLLIN,
        revents: 0,
    };
    while !SUP_STOP.load(Ordering::Relaxed) {
        let rc = libc::poll(&mut pfd, 1, -1);
        if rc < 0 {
            if *libc::__errno_location() == libc::EINTR {
                continue;
            }
            break;
        }
        break;
    }
    libc::close(stop_fd);

    // Safety ceiling so ProbeProcess::drop can never hang even on D-state children.
    install_sup_signal(libc::SIGALRM);
    libc::alarm(2);

    libc::kill(-child_pid, libc::SIGKILL);
    libc::kill(child_pid, libc::SIGKILL);

    let mut status: libc::c_int = 0;
    loop {
        let rc = libc::waitpid(child_pid, &mut status, 0);
        if rc < 0 && *libc::__errno_location() == libc::EINTR {
            if SUP_STOP.load(Ordering::Relaxed) {
                break;
            }
            continue;
        }
        break;
    }

    // Sweep reparented descendants until ECHILD or `/proc/.../children` unavailable.
    for _ in 0..64 {
        let killed = kill_direct_children(sup_pid);
        let mut no_more = false;
        loop {
            let rc = libc::waitpid(-1, &mut status, libc::WNOHANG);
            if rc > 0 {
                continue;
            }
            if rc < 0 && *libc::__errno_location() == libc::ECHILD {
                no_more = true;
            }
            break;
        }
        if no_more {
            break;
        }
        match killed {
            None | Some(0) => break,
            Some(_) => {
                let rc = libc::waitpid(-1, &mut status, 0);
                if rc < 0 {
                    let err = *libc::__errno_location();
                    if err == libc::ECHILD || err == libc::EINTR {
                        break;
                    }
                }
            }
        }
    }
    libc::_exit(0);
}

pub fn spawn_probe(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    provider: bool,
) -> io::Result<(ProbeProcess, File, File)> {
    let program = argv
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let (envp_c, path_override) = build_envp(provider, env)?;
    let resolved = resolve_executable(program, path_override.as_deref())?;
    let prog_c = CString::new(resolved.as_os_str().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let cwd_c = CString::new(cwd.as_os_str().as_bytes())
        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
    let mut argv_c = Vec::with_capacity(argv.len());
    for a in argv {
        argv_c.push(
            CString::new(a.as_bytes()).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?,
        );
    }
    let mut argv_ptrs: Vec<*const libc::c_char> = argv_c.iter().map(|s| s.as_ptr()).collect();
    argv_ptrs.push(std::ptr::null());
    let mut envp_ptrs: Vec<*const libc::c_char> = envp_c.iter().map(|s| s.as_ptr()).collect();
    envp_ptrs.push(std::ptr::null());

    let stdin_p = pipe_cloexec()?;
    let stdout_p = match pipe_cloexec() {
        Ok(p) => p,
        Err(e) => {
            unsafe {
                libc::close(stdin_p[0]);
                libc::close(stdin_p[1]);
            }
            return Err(e);
        }
    };
    let stop_p = match pipe_cloexec() {
        Ok(p) => p,
        Err(e) => {
            unsafe {
                for fd in [stdin_p[0], stdin_p[1], stdout_p[0], stdout_p[1]] {
                    libc::close(fd);
                }
            }
            return Err(e);
        }
    };
    let err_p = match pipe_cloexec() {
        Ok(p) => p,
        Err(e) => {
            unsafe {
                for fd in [
                    stdin_p[0], stdin_p[1], stdout_p[0], stdout_p[1], stop_p[0], stop_p[1],
                ] {
                    libc::close(fd);
                }
            }
            return Err(e);
        }
    };

    unsafe {
        let parent_pid = libc::getpid();
        let sup_pid = libc::fork();
        if sup_pid < 0 {
            let err = io::Error::last_os_error();
            for fd in [
                stdin_p[0], stdin_p[1], stdout_p[0], stdout_p[1], stop_p[0], stop_p[1], err_p[0],
                err_p[1],
            ] {
                libc::close(fd);
            }
            return Err(err);
        }
        if sup_pid == 0 {
            SUP_STOP.store(false, Ordering::Relaxed);
            install_sup_signal(libc::SIGTERM);
            // SIGTERM (not SIGKILL) so the supervisor still runs its descendant
            // sweep when the interface exits mid-probe.
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0);
            if libc::getppid() != parent_pid {
                libc::_exit(1);
            }
            libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0);
            libc::close(stdin_p[1]);
            libc::close(stdout_p[0]);
            libc::close(stop_p[1]);
            libc::close(err_p[0]);

            let sup_self = libc::getpid();
            let child_pid = libc::fork();
            if child_pid < 0 {
                write_errno_and_exit(err_p[1], 126);
            }
            if child_pid == 0 {
                libc::setpgid(0, 0);
                libc::signal(libc::SIGTERM, libc::SIG_DFL);
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0);
                if libc::getppid() != sup_self {
                    libc::_exit(1);
                }
                if libc::chdir(cwd_c.as_ptr()) != 0 {
                    write_errno_and_exit(err_p[1], 126);
                }
                libc::dup2(stdin_p[0], libc::STDIN_FILENO);
                libc::dup2(stdout_p[1], libc::STDOUT_FILENO);
                let devnull = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
                if devnull >= 0 {
                    libc::dup2(devnull, libc::STDERR_FILENO);
                    if devnull > 2 {
                        libc::close(devnull);
                    }
                }
                libc::execve(prog_c.as_ptr(), argv_ptrs.as_ptr(), envp_ptrs.as_ptr());
                write_errno_and_exit(err_p[1], 127);
            }
            libc::close(stdin_p[0]);
            libc::close(stdout_p[1]);
            libc::close(err_p[1]);
            let stop_fd = if stop_p[0] != 3 {
                libc::dup2(stop_p[0], 3);
                libc::close(stop_p[0]);
                3
            } else {
                3
            };
            if libc::syscall(libc::SYS_close_range, 4u32, u32::MAX, 0u32) != 0 {
                let max_fd = libc::sysconf(libc::_SC_OPEN_MAX).clamp(64, 4096) as RawFd;
                for fd in 4..max_fd {
                    libc::close(fd);
                }
            }
            for fd in 0..=2 {
                libc::close(fd);
            }
            run_supervisor(sup_self, child_pid, stop_fd);
        }

        libc::close(stdin_p[0]);
        libc::close(stdout_p[1]);
        libc::close(stop_p[0]);
        libc::close(err_p[1]);

        let mut err_buf = [0u8; 4];
        let mut got = 0usize;
        while got < err_buf.len() {
            let n = libc::read(
                err_p[0],
                err_buf[got..].as_mut_ptr().cast(),
                err_buf.len() - got,
            );
            if n < 0 {
                if *libc::__errno_location() == libc::EINTR {
                    continue;
                }
                break;
            }
            if n == 0 {
                break;
            }
            got += n as usize;
        }
        libc::close(err_p[0]);

        let guard = ProbeProcess {
            sup_pid,
            stop_fd: stop_p[1],
        };
        if got == 4 {
            libc::close(stdin_p[1]);
            libc::close(stdout_p[0]);
            drop(guard);
            return Err(io::Error::from_raw_os_error(i32::from_ne_bytes(err_buf)));
        }
        Ok((
            guard,
            File::from_raw_fd(stdin_p[1]),
            File::from_raw_fd(stdout_p[0]),
        ))
    }
}
