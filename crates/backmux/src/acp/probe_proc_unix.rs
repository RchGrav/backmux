//! Non-Linux Unix isolated probe runner with macOS `libproc`
//! (`proc_listchildpids`) descendant sweeping so `setsid()` grandchildren are
//! terminated on drop.

#[cfg(target_os = "macos")]
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::unix::io::{FromRawFd, IntoRawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

pub struct ProbeProcess(Child);

#[cfg(target_os = "macos")]
extern "C" {
    fn proc_listchildpids(
        ppid: libc::pid_t,
        buffer: *mut libc::c_void,
        buffersize: libc::c_int,
    ) -> libc::c_int;
}

#[cfg(target_os = "macos")]
fn direct_children(ppid: libc::pid_t) -> Vec<libc::pid_t> {
    let mut cap: usize = 64;
    loop {
        let mut buf: Vec<libc::pid_t> = vec![0; cap];
        let bytes = (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let got = unsafe { proc_listchildpids(ppid, buf.as_mut_ptr().cast(), bytes) };
        if got <= 0 {
            return Vec::new();
        }
        let n = got as usize;
        if n < cap || cap >= 4096 {
            buf.truncate(n.min(buf.len()));
            buf.retain(|&p| p > 1 && p != ppid);
            return buf;
        }
        cap *= 2;
    }
}

#[cfg(target_os = "macos")]
fn descendants_of(root: libc::pid_t) -> Vec<libc::pid_t> {
    let mut out = Vec::new();
    let mut queue = VecDeque::from([root]);
    while let Some(cur) = queue.pop_front() {
        for child in direct_children(cur) {
            if !out.contains(&child) {
                out.push(child);
                queue.push_back(child);
            }
        }
    }
    out
}

/// Race-free macOS process-tree sweep for a child whose own process group is `root`:
/// 1. Stops `root`'s own process group FIRST before walking `libproc`.
/// 2. Iteratively stops any newly discovered descendants (individual PIDs only —
///    never signalling a process group the probe did not create).
/// 3. Re-verifies each PID's parent chain against `root` right before `SIGKILL`.
/// 4. Kills `root`'s own process group and optionally reaps `root` (pass
///    `reap_root = false` when `std::process::Child::wait()` will reap it,
///    avoiding a double-reap race on a reused PID).
#[cfg(target_os = "macos")]
pub fn sweep_macos_tree(root: libc::pid_t, reap_root: bool) {
    if root <= 1 {
        return;
    }
    unsafe {
        libc::kill(-root, libc::SIGSTOP);
        libc::kill(root, libc::SIGSTOP);
    }
    let mut stopped: Vec<libc::pid_t> = Vec::new();
    for _ in 0..4 {
        let desc = descendants_of(root);
        let mut added = false;
        for p in desc {
            if !stopped.contains(&p) && descendants_of(root).contains(&p) {
                unsafe {
                    libc::kill(p, libc::SIGSTOP);
                }
                stopped.push(p);
                added = true;
            }
        }
        if !added {
            break;
        }
    }
    // Re-verify parent chain one final time right before SIGKILL (never kill(-p)).
    for p in descendants_of(root) {
        unsafe {
            libc::kill(p, libc::SIGKILL);
        }
    }
    unsafe {
        libc::kill(-root, libc::SIGKILL);
        libc::kill(root, libc::SIGKILL);
    }
    if reap_root {
        let mut status: libc::c_int = 0;
        loop {
            let rc = unsafe { libc::waitpid(root, &mut status, 0) };
            if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            break;
        }
    }
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        let pid = self.0.id() as libc::pid_t;
        if pid > 0 {
            #[cfg(target_os = "macos")]
            {
                // Let `self.0.wait()` be the single reaper of `pid` so a reused
                // PID is never waited on twice.
                sweep_macos_tree(pid, false);
                let _ = self.0.wait();
                return;
            }
            #[cfg(not(target_os = "macos"))]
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
    provider: bool,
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
    if provider {crate::acp::provider_setup::clear_inherited(&mut cmd);}
    for (k, v) in env {
        cmd.env(k, v);
    }
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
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
    let stdin = unsafe { File::from_raw_fd(stdin_raw) };
    let stdout = unsafe { File::from_raw_fd(stdout_raw) };
    Ok((ProbeProcess(child), stdin, stdout))
}
