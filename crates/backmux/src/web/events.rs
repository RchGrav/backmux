//! Event-driven filesystem watcher bridging Backmux's `DirWatcher` into Tokio.
//!
//! Uses `DirWatcher::database_dirs` (without `IN_CLOSE_WRITE`) for SQLite task
//! directories so read queries never trigger self-waking notification loops.
use crate::events::DirWatcher;
use serde::Serialize;
use std::collections::BTreeSet;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use crate::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::unix::AsyncFd;
use tokio::sync::{broadcast, watch};

/// Coalesced change event broadcast to connected WebSocket clients.
#[derive(Clone, Debug, Serialize)]
pub struct ChangeEvent {
    pub seq: u64,
    pub kind: &'static str,
    pub ts_ms: i64,
}

/// Shared monotonic event hub backed by OS directory watches (zero polling).
pub struct EventHub {
    seq: AtomicU64,
    tx: broadcast::Sender<ChangeEvent>,
}

impl EventHub {
    pub fn new() -> Arc<Self> {
        let (tx, _) = broadcast::channel(256);
        Arc::new(Self {
            seq: AtomicU64::new(1),
            tx,
        })
    }

    pub fn current_seq(&self) -> u64 {
        self.seq.load(Ordering::SeqCst)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ChangeEvent> {
        self.tx.subscribe()
    }

    pub fn publish(&self, kind: &'static str) -> ChangeEvent {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let ev = ChangeEvent { seq, kind, ts_ms };
        let _ = self.tx.send(ev.clone());
        ev
    }
}

pub(super) struct WatcherFd(pub(super) DirWatcher);

impl AsRawFd for WatcherFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.fd()
    }
}

/// Spawn zero-polling watch tasks for SQLite task/workflow dirs and store logs/runs.
pub fn spawn_watchers(
    hub: Arc<EventHub>,
    store_dir: PathBuf,
    project_root: PathBuf,
    shutdown: watch::Receiver<bool>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let tasks_dir = store_dir.join("tasks");
    let logs_dir = store_dir.join("logs");
    let runs_dir = store_dir.join("runs");
    let chat_dir = store_dir.join("chat");
    let links_dir = store_dir.join("links");
    for d in [&tasks_dir, &logs_dir, &runs_dir, &chat_dir, &links_dir] {
        ensure_private_dir(d);
    }

    let mut handles = Vec::new();
    // Arm database_dirs BEFORE any snapshot is read by clients (no IN_CLOSE_WRITE).
    if let Ok(db_watch) = DirWatcher::database_dirs(&[tasks_dir.as_path(), project_root.as_path()]) {
        if db_watch.fd() >= 0 {
            handles.push(spawn_fd_loop(
                db_watch,
                "tracker",
                Arc::clone(&hub),
                shutdown.clone(),
            ));
        }
    }

    let mut log_watch = DirWatcher::new();
    let sync_set: BTreeSet<PathBuf> = [logs_dir, runs_dir].into_iter().collect();
    log_watch.sync_dirs(&sync_set);
    if log_watch.fd() >= 0 {
        handles.push(spawn_fd_loop(log_watch, "activity", Arc::clone(&hub), shutdown.clone()));
    }

    let mut chat_watch = DirWatcher::new();
    let chat_set: BTreeSet<PathBuf> = [chat_dir, links_dir].into_iter().collect();
    chat_watch.sync_dirs(&chat_set);
    if chat_watch.fd() >= 0 {
        handles.push(spawn_fd_loop(chat_watch, "chat", hub, shutdown));
    }
    handles
}

pub(super) fn register_watcher(watcher: DirWatcher) -> io::Result<AsyncFd<WatcherFd>> {
    // SAFETY: WatcherFd owns the same open descriptor until AsyncFd deregisters it.
    unsafe { AsyncFd::register_with_interest(WatcherFd(watcher), tokio::io::Interest::READABLE) }
        .map_err(Into::into)
}

fn spawn_fd_loop(
    watcher: DirWatcher,
    kind: &'static str,
    hub: Arc<EventHub>,
    mut shutdown: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Ok(mut async_fd) = register_watcher(watcher) else {
            return;
        };
        loop {
            tokio::select! {
                res = shutdown.changed() => {
                    if res.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                ready = async_fd.readable_mut() => {
                    match ready {
                        Ok(mut guard) => {
                            let changed = guard.get_inner_mut().0.drain();
                            guard.clear_ready();
                            if changed {
                                hub.publish(kind);
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            }
        }
    })
}

fn ensure_private_dir(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
    }
}
