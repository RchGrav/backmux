//! Non-Linux Unix isolated probe runner with macOS `sysctl(KERN_PROC_ALL)`
//! descendant sweeping so `setsid()` grandchildren are terminated on drop.

use std::fs::File;
use std::io;
use std::os::unix::io::{FromRawFd, IntoRawFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

pub struct ProbeProcess(Child);

#[cfg(target_os = "macos")]
fn collect_descendants(root: libc::pid_t) -> Vec<libc::pid_t> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL, 0];
    let mut len: usize = 0;
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
        || len == 0
    {
        return Vec::new();
    }
    let count = len / std::mem::size_of::<libc::kinfo_proc>() + 16;
    let mut buf: Vec<libc::kinfo_proc> = vec![unsafe { std::mem::zeroed() }; count];
    let mut buf_len = buf.len() * std::mem::size_of::<libc::kinfo_proc>();
    if unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut buf_len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Vec::new();
    }
    let n = buf_len / std::mem::size_of::<libc::kinfo_proc>();
    let mut tree = vec![root];
    loop {
        let before = tree.len();
        for kp in &buf[..n] {
            let p = kp.kp_proc.p_pid;
            let pp = kp.kp_eproc.e_ppid;
            if p > 1 && tree.contains(&pp) && !tree.contains(&p) {
                tree.push(p);
            }
        }
        if tree.len() == before {
            break;
        }
    }
    tree.retain(|&p| p != root);
    tree
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        let pid = self.0.id() as libc::pid_t;
        if pid > 0 {
            #[cfg(target_os = "macos")]
            {
                // Pause tree before walking so `setsid()` grandchildren cannot fork
                // past the snapshot, then kill every descendant and its process group.
                let first = collect_descendants(pid);
                unsafe {
                    libc::kill(-pid, libc::SIGSTOP);
                    libc::kill(pid, libc::SIGSTOP);
                    for &p in &first {
                        libc::kill(p, libc::SIGSTOP);
                    }
                }
                let mut all = first;
                for p in collect_descendants(pid) {
                    if !all.contains(&p) {
                        all.push(p);
                    }
                }
                for &p in &all {
                    unsafe {
                        libc::kill(-p, libc::SIGKILL);
                        libc::kill(p, libc::SIGKILL);
                    }
                }
            }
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
    let stdin = unsafe { File::from_raw_fd(stdin_raw) };
    let stdout = unsafe { File::from_raw_fd(stdout_raw) };
    Ok((ProbeProcess(child), stdin, stdout))
}
