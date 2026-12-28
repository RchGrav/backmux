//! Event-driven `RecordIndexActor` owning `DirWatcher` (`inotify`/`EVFILT_VNODE`),
//! a bounded command channel, and a non-blocking wake pipe to the compositor.
//! Registers OS watches BEFORE the initial scan, waits with `poll(..., -1)`
//! (zero polling), and joins cleanly on drop.
use super::model::IndexSnapshot;
use super::scan::{IncrementalIndex, StorePaths};
use backmux::events::DirWatcher;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};

const CMD_CHANNEL_CAP: usize = 16;

enum ActorCmd {
    RefreshAsync,
    RefreshSync(SyncSender<()>),
    Shutdown,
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
    let _ = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
}

fn drain_pipe(fd: RawFd) -> bool {
    let mut buf = [0u8; 64];
    let mut got = false;
    loop {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            got = true;
        } else {
            break;
        }
    }
    got
}

pub(crate) struct RecordIndexActor {
    shared: Arc<RwLock<Arc<IndexSnapshot>>>,
    comp_wake_rx: OwnedFd,
    cmd_tx: SyncSender<ActorCmd>,
    cmd_wake_tx: OwnedFd,
    worker: Option<JoinHandle<()>>,
}

impl RecordIndexActor {
    pub fn spawn(paths: StorePaths) -> std::io::Result<Self> {
        let (comp_wake_rx, comp_wake_tx) = nonblock_cloexec_pipe()?;
        let (cmd_wake_rx, cmd_wake_tx) = nonblock_cloexec_pipe()?;
        let (cmd_tx, cmd_rx) = mpsc::sync_channel::<ActorCmd>(CMD_CHANNEL_CAP);
        let shared = Arc::new(RwLock::new(Arc::new(IndexSnapshot::default())));
        let shared_worker = Arc::clone(&shared);

        let worker = thread::Builder::new()
            .name("record-index".into())
            .spawn(move || {
                actor_loop(paths, shared_worker, cmd_rx, cmd_wake_rx, comp_wake_tx);
            })?;

        Ok(Self {
            shared,
            comp_wake_rx,
            cmd_tx,
            cmd_wake_tx,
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
        signal_pipe(self.cmd_wake_tx.as_raw_fd());
    }

    /// Triggers one incremental scan on the actor thread and waits for its
    /// completion via a bounded oneshot channel.
    pub fn sync_now(&self) -> Arc<IndexSnapshot> {
        let (reply_tx, reply_rx) = mpsc::sync_channel::<()>(1);
        if self.cmd_tx.send(ActorCmd::RefreshSync(reply_tx)).is_ok() {
            signal_pipe(self.cmd_wake_tx.as_raw_fd());
            let _ = reply_rx.recv();
        }
        self.drain_wake();
        self.snapshot()
    }
}

impl Drop for RecordIndexActor {
    fn drop(&mut self) {
        let _ = self.cmd_tx.try_send(ActorCmd::Shutdown);
        signal_pipe(self.cmd_wake_tx.as_raw_fd());
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn arm_watcher(watcher: &mut DirWatcher, index: &IncrementalIndex) {
    let dirs = index.watch_dirs();
    watcher.sync_dirs(&dirs);
    let files = index.watch_files();
    let refs: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
    watcher.sync_files(&refs);
}

fn actor_loop(
    paths: StorePaths,
    shared: Arc<RwLock<Arc<IndexSnapshot>>>,
    cmd_rx: Receiver<ActorCmd>,
    cmd_wake_rx: OwnedFd,
    comp_wake_tx: OwnedFd,
) {
    let mut index = IncrementalIndex::new(paths);
    let mut watcher = DirWatcher::new();

    // Register OS directory watches BEFORE the initial scan (eliminates race).
    arm_watcher(&mut watcher, &index);
    let initial = Arc::new(index.scan(true));
    // Arm any newly discovered subdirectories (active .pinot launch dirs, links/*.status).
    arm_watcher(&mut watcher, &index);
    if let Ok(mut guard) = shared.write() {
        *guard = initial;
    }
    signal_pipe(comp_wake_tx.as_raw_fd());

    let cmd_fd = cmd_wake_rx.as_raw_fd();
    loop {
        let mut pfds = [
            libc::pollfd {
                fd: watcher.fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: cmd_fd,
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
        if rc < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        let mut need_scan = false;
        let mut shutdown = false;
        let mut sync_waiters: Vec<SyncSender<()>> = Vec::new();

        if pfds[0].revents != 0 {
            watcher.drain();
            need_scan = true;
        }
        if pfds[1].revents != 0 {
            drain_pipe(cmd_fd);
            while let Ok(cmd) = cmd_rx.try_recv() {
                match cmd {
                    ActorCmd::RefreshAsync => need_scan = true,
                    ActorCmd::RefreshSync(reply) => {
                        need_scan = true;
                        sync_waiters.push(reply);
                    }
                    ActorCmd::Shutdown => shutdown = true,
                }
            }
            if pfds[1].revents & libc::POLLHUP != 0 {
                shutdown = true;
            }
        }

        if shutdown {
            for w in sync_waiters {
                let _ = w.try_send(());
            }
            break;
        }

        if need_scan {
            // Re-arm watches BEFORE scanning so any concurrent mutation is captured.
            arm_watcher(&mut watcher, &index);
            let snap = Arc::new(index.scan(true));
            arm_watcher(&mut watcher, &index);
            if let Ok(mut guard) = shared.write() {
                *guard = snap;
            }
            signal_pipe(comp_wake_tx.as_raw_fd());
            for w in sync_waiters {
                let _ = w.try_send(());
            }
        }
    }
}
