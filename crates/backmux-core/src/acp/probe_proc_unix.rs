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
fn snapshot_proc_table() -> Vec<(libc::pid_t, libc::pid_t)> {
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
    buf[..n]
        .iter()
        .filter(|kp| kp.kp_proc.p_pid > 1)
        .map(|kp| (kp.kp_proc.p_pid, kp.kp_eproc.e_ppid))
        .collect()
}

#[cfg(target_os = "macos")]
fn descendants_of(root: libc::pid_t, table: &[(libc::pid_t, libc::pid_t)]) -> Vec<libc::pid_t> {
    let mut tree = vec![root];
    loop {
        let before = tree.len();
        for &(p, pp) in table {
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

/// Race-free macOS process-tree sweep for a child whose own process group is `root`:
/// 1. Stops `root`'s own process group FIRST before walking `sysctl`.
/// 2. Iteratively stops any newly discovered descendants (individual PIDs only —
///    never signalling a process group the probe did not create).
/// 3. Re-verifies each PID's parent chain against `root` right before `SIGKILL`.
/// 4. Kills `root`'s own process group and reaps `root`.
#[cfg(target_os = "macos")]
pub fn sweep_macos_tree(root: libc::pid_t) {
    if root <= 1 {
        return;
    }
    unsafe {
        libc::kill(-root, libc::SIGSTOP);
        libc::kill(root, libc::SIGSTOP);
    }
    let mut stopped: Vec<libc::pid_t> = Vec::new();
    for _ in 0..4 {
        let table = snapshot_proc_table();
        let desc = descendants_of(root, &table);
        let mut added = false;
        for p in desc {
            if !stopped.contains(&p) {
                // Re-verify parent chain immediately before stopping p.
                let fresh = snapshot_proc_table();
                if descendants_of(root, &fresh).contains(&p) {
                    unsafe {
                        libc::kill(p, libc::SIGSTOP);
                    }
                    stopped.push(p);
                    added = true;
                }
            }
        }
        if !added {
            break;
        }
    }
    // Re-verify parent chain one final time right before SIGKILL (never kill(-p)).
    let verified = descendants_of(root, &snapshot_proc_table());
    for p in verified {
        unsafe {
            libc::kill(p, libc::SIGKILL);
        }
    }
    unsafe {
        libc::kill(-root, libc::SIGKILL);
        libc::kill(root, libc::SIGKILL);
    }
    let mut status: libc::c_int = 0;
    loop {
        let rc = unsafe { libc::waitpid(root, &mut status, 0) };
        if rc < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
}

impl Drop for ProbeProcess {
    fn drop(&mut self) {
        let pid = self.0.id() as libc::pid_t;
        if pid > 0 {
            #[cfg(target_os = "macos")]
            {
                sweep_macos_tree(pid);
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
