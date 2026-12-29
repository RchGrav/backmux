//! Multi-lane single-slot background worker for `TodoPanel`:
//! each job category (`Refresh`, `Detail`, `Duplicates`, `Replay`, `Preview`)
//! owns an independent single-slot latest-wins queue with its own `AtomicU64`
//! generation so rapid Up/Down scrolls cancel intermediate detail loads in 0 ms
//! without clobbering unrelated refreshes, previews, or replay searches.

use super::worker_exec::WorkerRuntime;
use super::ViewTab;
use serde_json::Value;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

const NUM_LANES: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum TodoLane {
    Refresh = 0,
    Detail = 1,
    Duplicates = 2,
    Replay = 3,
    Preview = 4,
}

#[derive(Debug)]
pub(super) enum TodoJob {
    Refresh {
        open: bool,
        filter_query: String,
        selected_id: Option<i64>,
        tab: ViewTab,
    },
    LoadDetail {
        id: i64,
    },
    SearchDuplicates {
        query: String,
    },
    OpenReplayAt {
        issue_id: i64,
        event_seq: Option<i64>,
        run: Option<i64>,
        time_ms: Option<i64>,
    },
    ReplaySearch {
        target: String,
        query: String,
    },
    ReplayEdit {
        handle: String,
        command: String,
    },
    Preview {
        issue_id: i64,
    },
}

impl TodoJob {
    pub(super) fn lane(&self) -> TodoLane {
        match self {
            Self::Refresh { .. } => TodoLane::Refresh,
            Self::LoadDetail { .. } => TodoLane::Detail,
            Self::SearchDuplicates { .. } => TodoLane::Duplicates,
            Self::OpenReplayAt { .. } | Self::ReplaySearch { .. } | Self::ReplayEdit { .. } => {
                TodoLane::Replay
            }
            Self::Preview { .. } => TodoLane::Preview,
        }
    }
}

#[derive(Debug)]
pub(super) enum TodoResult {
    Refresh {
        open: bool,
        status: Option<Value>,
        issues: Option<Vec<Value>>,
        detail: Option<(i64, Value, Vec<Value>)>,
        leaderboard: Option<Vec<Value>>,
    },
    Detail {
        id: i64,
        show: Option<Value>,
        runs: Option<Vec<Value>>,
    },
    Duplicates {
        issues: Vec<Value>,
    },
    ReplayAt {
        issue_id: i64,
        outcome: Result<Value, String>,
    },
    ReplaySearch {
        handle: Option<String>,
        text: String,
    },
    ReplayEdit {
        text: Option<String>,
    },
    Preview {
        outcome: Result<Option<String>, String>,
    },
}

struct PendingSlots {
    pending: [Option<(u64, TodoJob)>; NUM_LANES],
    retarget: Option<(PathBuf, String)>,
    shutdown: bool,
    #[cfg(test)]
    paused: bool,
}

struct Shared {
    latest_gen: [AtomicU64; NUM_LANES],
    slot: (Mutex<PendingSlots>, Condvar),
    results: Mutex<[Option<(u64, TodoResult)>; NUM_LANES]>,
    detail_loads: AtomicUsize,
    alive: AtomicBool,
    exited: Arc<AtomicBool>,
}

pub(super) struct TodoWorker {
    shared: Arc<Shared>,
    wake_rx: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

fn create_wake_pipe() -> Option<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return None;
    }
    unsafe {
        for fd in fds {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
            let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        Some((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

fn signal_wake(fd: RawFd) {
    let byte = [1u8; 1];
    loop {
        let rc = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
        if rc >= 0 {
            break;
        }
        if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
}

fn drain_wake(fd: RawFd) {
    let mut buf = [0u8; 64];
    loop {
        let rc = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if rc > 0 {
            continue;
        }
        if rc < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
}

fn panic_fallback(lane: usize) -> Option<TodoResult> {
    match lane {
        3 => Some(TodoResult::ReplaySearch {
            handle: None,
            text: "Recording worker error.".into(),
        }),
        4 => Some(TodoResult::Preview {
            outcome: Err("Prompt preview worker error.".into()),
        }),
        _ => None,
    }
}

impl TodoWorker {
    pub(super) fn new(store_dir: PathBuf, project_root: PathBuf, project_scope: String) -> Self {
        let (wake_rx, wake_tx) = create_wake_pipe().expect("cannot create todo worker wake pipe");
        let shared = Arc::new(Shared {
            latest_gen: std::array::from_fn(|_| AtomicU64::new(0)),
            slot: (
                Mutex::new(PendingSlots {
                    pending: std::array::from_fn(|_| None),
                    retarget: None,
                    shutdown: false,
                    #[cfg(test)]
                    paused: false,
                }),
                Condvar::new(),
            ),
            results: Mutex::new(std::array::from_fn(|_| None)),
            detail_loads: AtomicUsize::new(0),
            alive: AtomicBool::new(true),
            exited: Arc::new(AtomicBool::new(false)),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("backmux-todo-worker".into())
            .spawn(move || {
                let mut rt = WorkerRuntime::new(store_dir, project_root, project_scope);
                loop {
                    let next_item = {
                        let (lock, cvar) = &worker_shared.slot;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if let Some((root, scope)) = guard.retarget.take() {
                                drop(guard);
                                rt.retarget(root, scope);
                                guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                                continue;
                            }
                            if guard.shutdown {
                                worker_shared.alive.store(false, Ordering::Release);
                                worker_shared.exited.store(true, Ordering::Release);
                                return;
                            }
                            #[cfg(test)]
                            let paused = guard.paused;
                            #[cfg(not(test))]
                            let paused = false;
                            if !paused {
                                if let Some(lane) =
                                    guard.pending.iter().position(Option::is_some)
                                {
                                    let (gen, job) = guard.pending[lane].take().unwrap();
                                    break (lane, gen, job);
                                }
                            }
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let (lane, gen, job) = next_item;
                    let res = match catch_unwind(AssertUnwindSafe(|| {
                        rt.run_job(
                            &worker_shared.latest_gen[lane],
                            &worker_shared.detail_loads,
                            gen,
                            job,
                        )
                    })) {
                        Ok(r) => r,
                        Err(_) => panic_fallback(lane),
                    };
                    if let Some(res) = res {
                        let mut out = worker_shared
                            .results
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if worker_shared.latest_gen[lane].load(Ordering::Acquire) == gen {
                            out[lane] = Some((gen, res));
                            signal_wake(wake_tx.as_raw_fd());
                        }
                    }
                }
            })
            .ok();
        if thread.is_none() {
            shared.alive.store(false, Ordering::Release);
            shared.exited.store(true, Ordering::Release);
        }
        Self {
            shared,
            wake_rx,
            thread,
        }
    }

    pub(super) fn wake_fd(&self) -> RawFd {
        if self.shared.alive.load(Ordering::Acquire) {
            self.wake_rx.as_raw_fd()
        } else {
            -1
        }
    }

    pub(super) fn submit(&self, job: TodoJob) {
        if !self.shared.alive.load(Ordering::Acquire) {
            return;
        }
        let lane = job.lane() as usize;
        let gen = {
            let mut out = self.shared.results.lock().unwrap_or_else(|e| e.into_inner());
            let next = self.shared.latest_gen[lane].fetch_add(1, Ordering::AcqRel) + 1;
            out[lane] = None;
            if out.iter().all(Option::is_none) {
                drain_wake(self.wake_rx.as_raw_fd());
            }
            next
        };
        let (lock, cvar) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending[lane] = Some((gen, job));
        drop(guard);
        cvar.notify_one();
    }

    pub(super) fn cancel_lane(&self, lane: TodoLane) {
        let idx = lane as usize;
        {
            let mut out = self.shared.results.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.latest_gen[idx].fetch_add(1, Ordering::AcqRel);
            out[idx] = None;
            if out.iter().all(Option::is_none) {
                drain_wake(self.wake_rx.as_raw_fd());
            }
        }
        let (lock, _) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending[idx] = None;
    }

    /// Retargets the worker to a new project root/scope asynchronously without
    /// blocking the compositor thread in `Drop::join()`.
    pub(super) fn retarget(&self, project_root: PathBuf, project_scope: String) {
        {
            let mut out = self.shared.results.lock().unwrap_or_else(|e| e.into_inner());
            for g in &self.shared.latest_gen {
                g.fetch_add(1, Ordering::AcqRel);
            }
            for slot in out.iter_mut() {
                *slot = None;
            }
            drain_wake(self.wake_rx.as_raw_fd());
        }
        let (lock, cvar) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        for slot in guard.pending.iter_mut() {
            *slot = None;
        }
        guard.retarget = Some((project_root, project_scope));
        drop(guard);
        cvar.notify_one();
    }

    pub(super) fn take_results(&self) -> Vec<TodoResult> {
        let mut out = self.shared.results.lock().unwrap_or_else(|e| e.into_inner());
        drain_wake(self.wake_rx.as_raw_fd());
        let mut ready = Vec::new();
        for (lane, slot) in out.iter_mut().enumerate() {
            if let Some((gen, res)) = slot.take() {
                if gen == self.shared.latest_gen[lane].load(Ordering::Acquire) {
                    ready.push(res);
                }
            }
        }
        ready
    }

    #[cfg(test)]
    pub(super) fn detail_loads_executed(&self) -> usize {
        self.shared.detail_loads.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(super) fn set_paused(&self, paused: bool) {
        let (lock, cvar) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.paused = paused;
        drop(guard);
        if !paused {
            cvar.notify_one();
        }
    }

    #[cfg(test)]
    pub(super) fn exited_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shared.exited)
    }
}

impl Drop for TodoWorker {
    fn drop(&mut self) {
        for g in &self.shared.latest_gen {
            g.fetch_add(1, Ordering::AcqRel);
        }
        let (lock, cvar) = &self.shared.slot;
        {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            for slot in guard.pending.iter_mut() {
                *slot = None;
            }
            #[cfg(test)]
            {
                guard.paused = false;
            }
        }
        cvar.notify_one();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
