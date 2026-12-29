//! Event-driven `RecordIndexActor` owning `DirWatcher` (`inotify`/`EVFILT_VNODE`),
//! `ProcExitWatcher` (`EVFILT_PROC`/`pidfd`), a bounded command channel, and a
//! non-blocking wake pipe to the compositor. Registers OS watches BEFORE the
//! initial scan, waits with `poll(..., -1)` (zero polling), and joins cleanly
//! on drop even if the bounded command channel is completely full.
use super::model::IndexSnapshot;
use super::proc_watch::ProcExitWatcher;
use super::scan::{IncrementalIndex, StorePaths};
use backmux::events::DirWatcher;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};

const CMD_CHANNEL_CAP: usize = 16;

enum ActorCmd {
    RefreshAsync,
    RefreshSync(SyncSender<()>),
}

fn nonblock_cloexec_pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1i32; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    for fd in fds {
        unsafe {
            let fl = libc::fcntl(fd, libc::F_GETFL);
            if fl >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
            }
            let fdfl = libc::fcntl(fd, libc::F_GETFD);
            if fdfl >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFD, fdfl | libc::FD_CLOEXEC);
            }
        }
    }
    // SAFETY: `pipe` succeeded and returned two freshly owned descriptors.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

fn signal_pipe(fd: RawFd) {
    let byte = [1u8; 1];
    loop {
        let n = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
        if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        break;
    }
}

fn drain_pipe(fd: RawFd) -> bool {
    let mut buf = [0u8; 64];
    let mut got = false;
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            got = true;
        } else if n < 0
            && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
        {
            continue;
        } else {
            break;
        }
    }
    got
}

pub(crate) struct RecordIndexActor {
    shared: Arc<RwLock<Arc<IndexSnapshot>>>,
    shutdown: Arc<AtomicBool>,
    comp_wake_rx: OwnedFd,
    cmd_tx: SyncSender<ActorCmd>,
    cmd_wake_tx: Option<OwnedFd>,
    worker: Option<JoinHandle<()>>,
}

impl RecordIndexActor {
    pub fn spawn(paths: StorePaths) -> std::io::Result<Self> {
        let (comp_wake_rx, comp_wake_tx) = nonblock_cloexec_pipe()?;
        let (cmd_wake_rx, cmd_wake_tx) = nonblock_cloexec_pipe()?;
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<ActorCmd>(CMD_CHANNEL_CAP);
        let shared = Arc::new(RwLock::new(Arc::new(IndexSnapshot::default())));
        let shutdown = Arc::new(AtomicBool::new(false));
        let shared_worker = Arc::clone(&shared);
        let shutdown_worker = Arc::clone(&shutdown);

        let worker = thread::Builder::new()
            .name("record-index".into())
            .spawn(move || {
                actor_loop(
                    paths,
                    shared_worker,
                    shutdown_worker,
                    cmd_rx,
                    cmd_wake_rx,
                    comp_wake_tx,
                );
            })?;

        Ok(Self {
            shared,
            shutdown,
            comp_wake_rx,
            cmd_tx,
            cmd_wake_tx: Some(cmd_wake_tx),
            worker: Some(worker),
        })
    }

    pub fn wake_fd(&self) -> RawFd {
        self.comp_wake_rx.as_raw_fd()
    }

    pub fn drain_wake(&self) -> bool {
        drain_pipe(self.comp_wake_rx.as_raw_fd())
    }

    pub fn snapshot(&self) -> Arc<IndexSnapshot> {
        self.shared
            .read()
            .map(|g| Arc::clone(&*g))
            .unwrap_or_else(|e| Arc::clone(&*e.into_inner()))
    }

    pub fn request_refresh(&self) {
        let _ = self.cmd_tx.try_send(ActorCmd::RefreshAsync);
        if let Some(tx) = &self.cmd_wake_tx {
            signal_pipe(tx.as_raw_fd());
        }
    }

    /// Triggers one incremental scan on the actor thread and waits for its
    /// completion via a bounded oneshot channel.
    pub fn sync_now(&self) -> Arc<IndexSnapshot> {
        let (reply_tx, reply_rx) = mpsc::sync_channel::<()>(1);
        if self.cmd_tx.send(ActorCmd::RefreshSync(reply_tx)).is_ok() {
            if let Some(tx) = &self.cmd_wake_tx {
                signal_pipe(tx.as_raw_fd());
            }
            let _ = reply_rx.recv();
        }
        self.drain_wake();
        self.snapshot()
    }
}

impl Drop for RecordIndexActor {
    fn drop(&mut self) {
        // Set atomic flag and close write end of cmd_wake_tx BEFORE joining so
        // shutdown never depends on bounded cmd_tx capacity or pipe buffer space.
        self.shutdown.store(true, Ordering::Release);
        if let Some(tx) = self.cmd_wake_tx.take() {
            signal_pipe(tx.as_raw_fd());
            drop(tx);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn sync_all_watchers(
    dir_watcher: &mut DirWatcher,
    proc_watcher: &mut ProcExitWatcher,
    index: &IncrementalIndex,
) -> (bool, bool) {
    let dirs = index.watch_dirs();
    let added_dirs = !dir_watcher.sync_dirs(&dirs).is_empty();
    let files = index.watch_files();
    let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    dir_watcher.sync_files(&refs);
    let pids = index.running_pids();
    let pid_exited = proc_watcher.sync_pids(&pids);
    (added_dirs, pid_exited)
}

fn publish_scan(
    index: &mut IncrementalIndex,
    dir_watcher: &mut DirWatcher,
    proc_watcher: &mut ProcExitWatcher,
    shared: &Arc<RwLock<Arc<IndexSnapshot>>>,
    comp_wake_tx: RawFd,
    force_running_pinot: bool,
) {
    // Re-arm watches BEFORE scanning so concurrent mutations are never missed.
    let _ = sync_all_watchers(dir_watcher, proc_watcher, index);
    let mut snap = index.scan(force_running_pinot);
    // Fixed-point arming (bounded to 4 hops for mkdir -p home/.config/backmux/layouts
    // or fast-exiting PIDs): whenever a newly created directory or PID was just
    // armed, re-scan once after arming so no file created before the watch was
    // installed can be missed.
    for _ in 0..4 {
        let (added_dirs, pid_exited) = sync_all_watchers(dir_watcher, proc_watcher, index);
        if !added_dirs && !pid_exited {
            break;
        }
        snap = index.scan(false);
    }
    if let Ok(mut guard) = shared.write() {
        *guard = Arc::new(snap);
    }
    signal_pipe(comp_wake_tx);
}

fn drain_sync_waiters(cmd_rx: &Receiver<ActorCmd>, extra: Vec<SyncSender<()>>) {
    for w in extra {
        let _ = w.try_send(());
    }
    while let Ok(cmd) = cmd_rx.try_recv() {
        if let ActorCmd::RefreshSync(w) = cmd {
            let _ = w.try_send(());
        }
    }
}

fn actor_loop(
    paths: StorePaths,
    shared: Arc<RwLock<Arc<IndexSnapshot>>>,
    shutdown: Arc<AtomicBool>,
    cmd_rx: Receiver<ActorCmd>,
    cmd_wake_rx: OwnedFd,
    comp_wake_tx: OwnedFd,
) {
    let mut index = IncrementalIndex::new(paths);
    let mut dir_watcher = DirWatcher::new();
    let mut proc_watcher = ProcExitWatcher::new();

    if !shutdown.load(Ordering::Acquire) {
        publish_scan(
            &mut index,
            &mut dir_watcher,
            &mut proc_watcher,
            &shared,
            comp_wake_tx.as_raw_fd(),
            true,
        );
    }

    let cmd_fd = cmd_wake_rx.as_raw_fd();
    loop {
        if shutdown.load(Ordering::Acquire) {
            drain_sync_waiters(&cmd_rx, Vec::new());
            break;
        }
        let mut pfds = [
            libc::pollfd {
                fd: dir_watcher.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: cmd_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: proc_watcher.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 3, -1) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        let mut need_scan = false;
        let mut force_running_pinot = false;
        let mut sync_waiters: Vec<SyncSender<()>> = Vec::new();
        let mut stop = shutdown.load(Ordering::Acquire);

        if pfds[0].revents != 0 {
            dir_watcher.drain();
            need_scan = true;
        }
        if pfds[2].revents != 0 {
            proc_watcher.drain();
            need_scan = true;
        }
        if pfds[1].revents != 0 {
            drain_pipe(cmd_fd);
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    ActorCmd::RefreshAsync => {
                        need_scan = true;
                        force_running_pinot = true;
                    }
                    ActorCmd::RefreshSync(reply) => {
                        need_scan = true;
                        force_running_pinot = true;
                        sync_waiters.push(reply);
                    }
                }
            }
            if pfds[1].revents & libc::POLLHUP != 0 {
                stop = true;
            }
        }

        if stop || shutdown.load(Ordering::Acquire) {
            drain_sync_waiters(&cmd_rx, sync_waiters);
            break;
        }

        if need_scan {
            publish_scan(
                &mut index,
                &mut dir_watcher,
                &mut proc_watcher,
                &shared,
                comp_wake_tx.as_raw_fd(),
                force_running_pinot,
            );
            for w in sync_waiters {
                let _ = w.try_send(());
            }
        }
    }
}
