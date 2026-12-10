//! Isolated subprocess lifecycle for ACP sign-in probes.
//!
//! On Linux, each probe runs under a lightweight forked supervisor that enables
//! `PR_SET_PDEATHSIG(SIGKILL)` and `PR_SET_CHILD_SUBREAPER(1)` (without setting
//! subreaper on the parent process). When the probe finishes, times out, or is
//! cancelled, the supervisor kills the probe process group and every descendant
//! — including `setsid()` / double-forked grandchildren reparented to it — and
//! reaps until `ECHILD` so zero probe processes ever leak.

use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::BTreeMap;
    use std::ffi::{CString, OsStr, OsString};
    use std::fs::File;
    use std::io;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::{FromRawFd, RawFd};
    use std::path::{Path, PathBuf};

    use crate::acp::probe_io::pipe_cloexec;

    pub struct ProbeProcess {
        sup_pid: libc::pid_t,
        stop_fd: RawFd,
    }

    impl Drop for ProbeProcess {
        fn drop(&mut self) {
            if self.stop_fd >= 0 {
                // SAFETY: `stop_fd` is owned exclusively by this `ProbeProcess`.
                unsafe {
                    libc::close(self.stop_fd);
                }
                self.stop_fd = -1;
            }
            if self.sup_pid > 0 {
                let mut status: libc::c_int = 0;
                loop {
                    // SAFETY: `sup_pid` is a direct child owned by this guard.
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
            let meta = std::fs::metadata(p)?;
            if meta.is_dir() {
                return Err(io::Error::from_raw_os_error(libc::EACCES));
            }
            return Ok(p.to_path_buf());
        }
        let path_env = match path_override {
            Some(v) => v.to_os_string(),
            None => std::env::var_os("PATH").unwrap_or_default(),
        };
        for dir in std::env::split_paths(&path_env) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let cand = dir.join(program);
            if let Ok(meta) = std::fs::metadata(&cand) {
                if meta.is_file() {
                    let c = CString::new(cand.as_os_str().as_bytes())
                        .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
                    // SAFETY: `c` is a valid NUL-terminated path string.
                    if unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0 {
                        return Ok(cand);
                    }
                }
            }
        }
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    }

    fn build_envp(overrides: &[(String, String)]) -> io::Result<(Vec<CString>, Option<OsString>)> {
        let mut map: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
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
            out.push(
                CString::new(bytes).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?,
            );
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

    /// Formats `/proc/<pid>/task/<pid>/children\0` into `buf` without allocating.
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
    /// `setsid()` grandchildren reparented to it via `PR_SET_CHILD_SUBREAPER`).
    unsafe fn kill_direct_children(sup_pid: libc::pid_t) {
        let mut path_buf = [0u8; 64];
        let path = fmt_children_path(sup_pid, &mut path_buf);
        let fd = libc::open(path, libc::O_RDONLY | libc::O_CLOEXEC);
        if fd < 0 {
            return;
        }
        let mut data = [0u8; 4096];
        let n = libc::read(fd, data.as_mut_ptr().cast(), data.len());
        libc::close(fd);
        if n <= 0 {
            return;
        }
        let mut cur: i64 = 0;
        let mut in_num = false;
        for &b in &data[..n as usize] {
            if b.is_ascii_digit() {
                cur = cur.saturating_mul(10).saturating_add((b - b'0') as i64);
                in_num = true;
            } else if in_num {
                if cur > 1 && cur <= i32::MAX as i64 {
                    let p = cur as libc::pid_t;
                    libc::kill(-p, libc::SIGKILL);
                    libc::kill(p, libc::SIGKILL);
                }
                cur = 0;
                in_num = false;
            }
        }
        if in_num && cur > 1 && cur <= i32::MAX as i64 {
            let p = cur as libc::pid_t;
            libc::kill(-p, libc::SIGKILL);
            libc::kill(p, libc::SIGKILL);
        }
    }

    /// Async-signal-safe supervisor main: waits for `stop_fd` to close, then
    /// kills and reaps the probe and all reparented descendants until `ECHILD`.
    unsafe fn run_supervisor(sup_pid: libc::pid_t, child_pid: libc::pid_t, stop_fd: RawFd) -> ! {
        let mut pfd = libc::pollfd {
            fd: stop_fd,
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let rc = libc::poll(&mut pfd, 1, -1);
            if rc < 0 && *libc::__errno_location() == libc::EINTR {
                continue;
            }
            break;
        }
        libc::close(stop_fd);

        libc::kill(-child_pid, libc::SIGKILL);
        libc::kill(child_pid, libc::SIGKILL);

        let mut status: libc::c_int = 0;
        loop {
            kill_direct_children(sup_pid);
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
            // Wait for one killed child to finish exiting, then loop to catch
            // any newly reparented `setsid()` grandchildren.
            let rc = libc::waitpid(-1, &mut status, 0);
            if rc < 0 && *libc::__errno_location() == libc::ECHILD {
                break;
            }
        }
        libc::_exit(0);
    }

    pub fn spawn_probe(
        argv: &[String],
        env: &[(String, String)],
        cwd: &Path,
    ) -> io::Result<(ProbeProcess, File, File)> {
        let program = argv
            .first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
        let (envp_c, path_override) = build_envp(env)?;
        let resolved = resolve_executable(program, path_override.as_deref())?;
        let prog_c = CString::new(resolved.as_os_str().as_bytes())
            .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        let cwd_c = CString::new(cwd.as_os_str().as_bytes())
            .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        let mut argv_c = Vec::with_capacity(argv.len());
        for a in argv {
            argv_c.push(
                CString::new(a.as_bytes())
                    .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?,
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
                    libc::close(stdin_p[0]);
                    libc::close(stdin_p[1]);
                    libc::close(stdout_p[0]);
                    libc::close(stdout_p[1]);
                }
                return Err(e);
            }
        };
        let err_p = match pipe_cloexec() {
            Ok(p) => p,
            Err(e) => {
                unsafe {
                    libc::close(stdin_p[0]);
                    libc::close(stdin_p[1]);
                    libc::close(stdout_p[0]);
                    libc::close(stdout_p[1]);
                    libc::close(stop_p[0]);
                    libc::close(stop_p[1]);
                }
                return Err(e);
            }
        };

        // SAFETY: only async-signal-safe syscalls execute between fork() and
        // execve()/_exit() in both the supervisor and adapter child.
        unsafe {
            let parent_pid = libc::getpid();
            let sup_pid = libc::fork();
            if sup_pid < 0 {
                let err = io::Error::last_os_error();
                for fd in [
                    stdin_p[0], stdin_p[1], stdout_p[0], stdout_p[1], stop_p[0], stop_p[1],
                    err_p[0], err_p[1],
                ] {
                    libc::close(fd);
                }
                return Err(err);
            }
            if sup_pid == 0 {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0);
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
                // Move `stop_p[0]` to fd 3 and close all other inherited fds
                // (since the supervisor never calls exec, O_CLOEXEC does not fire).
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
                let code = i32::from_ne_bytes(err_buf);
                return Err(io::Error::from_raw_os_error(code));
            }
            let stdin = File::from_raw_fd(stdin_p[1]);
            let stdout = File::from_raw_fd(stdout_p[0]);
            Ok((guard, stdin, stdout))
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::fs::File;
    use std::io;
    use std::os::unix::io::{FromRawFd, IntoRawFd};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    pub struct ProbeProcess(Child);

    impl Drop for ProbeProcess {
        fn drop(&mut self) {
            let pid = self.0.id() as libc::pid_t;
            if pid > 0 {
                // SAFETY: probe child runs in its own process group (`setpgid(0, 0)`).
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    pub fn spawn_probe(
        argv: &[String],
        env: &[(String, String)],
        cwd: &Path,
    ) -> io::Result<(ProbeProcess, File, File)> {
        let program = argv
            .first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
        let mut cmd = Command::new(program);
        cmd.args(&argv[1..])
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (k, v) in env {
            cmd.env(k, v);
        }
        // SAFETY: `setpgid(0, 0)` is async-signal-safe.
        unsafe {
            cmd.pre_exec(|| {
                libc::setpgid(0, 0);
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;
        let stdin_raw = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("stdin unavailable"))?
            .into_raw_fd();
        let stdout_raw = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("stdout unavailable"))?
            .into_raw_fd();
        // SAFETY: raw fds taken exclusively from `ChildStdin` and `ChildStdout`.
        let stdin = unsafe { File::from_raw_fd(stdin_raw) };
        let stdout = unsafe { File::from_raw_fd(stdout_raw) };
        Ok((ProbeProcess(child), stdin, stdout))
    }
}

pub use imp::{spawn_probe, ProbeProcess};

/// Spawns a probe adapter with isolated descendant cleanup.
pub fn spawn_isolated_probe(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
) -> io::Result<(ProbeProcess, File, File)> {
    spawn_probe(argv, env, cwd)
}
