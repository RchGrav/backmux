//! Multi-lane single-slot background worker and fd multiplexer for `AgentsPanel`:
//! offloads Monty recipes (`RefreshMatrix`, `CustomRecipe`), 47-harness `PATH`
//! scans + `Vault::open` (`LoadFormMeta`), and model catalog fetches (`CatalogFetch`)
//! into independent single-slot lanes so unrelated jobs never cancel each other or
//! strand loading spinners. Multiplexes `ChangesInbox::watch_fd()` and the worker's
//! wake pipe into one pollable `RawFd` without shadowing either source.

use super::form::{load_harnesses, HarnessChoice};
use super::matrix::{self, AgentsView, MatrixRow};
use crate::bmux::providers::{self, Endpoint};
use crate::bmux::Model;
use crate::util::sys::resolve_home_dir;
use crate::vault::Vault;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

const NUM_LANES: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AgentsLane {
    Catalog = 0,
    Matrix = 1,
    CustomRecipe = 2,
    FormMeta = 3,
}

pub(super) enum AgentsJob {
    CatalogFetch {
        endpoint: Endpoint,
        force: bool,
    },
    RefreshMatrix {
        view: AgentsView,
        cwd: Option<PathBuf>,
    },
    RefreshLeaderboard,
    CustomRecipe {
        cwd: Option<PathBuf>,
    },
    LoadFormMeta,
}

impl AgentsJob {
    fn lane(&self) -> AgentsLane {
        match self {
            Self::CatalogFetch { .. } => AgentsLane::Catalog,
            Self::RefreshMatrix { .. } | Self::RefreshLeaderboard => AgentsLane::Matrix,
            Self::CustomRecipe { .. } => AgentsLane::CustomRecipe,
            Self::LoadFormMeta => AgentsLane::FormMeta,
        }
    }
}

pub(super) enum AgentsResult {
    CatalogFetch {
        provider_id: String,
        outcome: Result<(Vec<Model>, Option<String>), String>,
    },
    Matrix {
        view: AgentsView,
        rows: Vec<MatrixRow>,
    },
    Leaderboard {
        rows: Vec<crate::personas::PersonaAccount>,
    },
    CustomRecipe {
        notice: String,
    },
    FormMeta {
        harnesses: Vec<HarnessChoice>,
        providers: Vec<Endpoint>,
        keys: Vec<(String, String)>,
    },
}

struct PendingSlots {
    pending: [Option<(u64, AgentsJob)>; NUM_LANES],
    shutdown: bool,
    #[cfg(test)]
    paused: bool,
}

struct Shared {
    latest_gen: [AtomicU64; NUM_LANES],
    slot: (Mutex<PendingSlots>, Condvar),
    results: Mutex<[Option<(u64, AgentsResult)>; NUM_LANES]>,
    alive: AtomicBool,
    exited: Arc<AtomicBool>,
}

pub(super) struct AgentsWorker {
    shared: Arc<Shared>,
    wake_rx: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

/// Multiplexes `changes_fd` (`DirWatcher`) and `wake_fd` (`AgentsWorker`) into
/// one OS-pollable fd (`kqueue` on macOS, `epoll` on Linux) so neither source
/// shadows the other while a worker job is in flight.
pub(super) struct WatchMux {
    mux_fd: RawFd,
    fallback_fd: RawFd,
}

impl WatchMux {
    pub(super) fn new(changes_fd: RawFd, wake_fd: RawFd) -> Self {
        let fallback_fd = if changes_fd >= 0 { changes_fd } else { wake_fd };
        #[cfg(target_os = "macos")]
        {
            let kq = unsafe { libc::kqueue() };
            if kq >= 0 {
                unsafe {
                    let _ = libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC);
                }
                let mut ok = true;
                for fd in [changes_fd, wake_fd] {
                    if fd < 0 {
                        continue;
                    }
                    let kev = libc::kevent {
                        ident: fd as usize,
                        filter: libc::EVFILT_READ,
                        flags: libc::EV_ADD,
                        fflags: 0,
                        data: 0,
                        udata: std::ptr::null_mut(),
                    };
                    let zero = libc::timespec {
                        tv_sec: 0,
                        tv_nsec: 0,
                    };
                    if unsafe {
                        libc::kevent(kq, &kev, 1, std::ptr::null_mut(), 0, &zero)
                    } != 0
                    {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    return Self {
                        mux_fd: kq,
                        fallback_fd,
                    };
                }
                unsafe {
                    let _ = libc::close(kq);
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            let ep = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
            if ep >= 0 {
                let mut ok = true;
                for fd in [changes_fd, wake_fd] {
                    if fd < 0 {
                        continue;
                    }
                    let mut ev = libc::epoll_event {
                        events: libc::EPOLLIN as u32,
                        u64: fd as u64,
                    };
                    if unsafe { libc::epoll_ctl(ep, libc::EPOLL_CTL_ADD, fd, &mut ev) } != 0 {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    return Self {
                        mux_fd: ep,
                        fallback_fd,
                    };
                }
                unsafe {
                    let _ = libc::close(ep);
                }
            }
        }
        Self {
            mux_fd: -1,
            fallback_fd,
        }
    }

    pub(super) fn fd(&self) -> RawFd {
        if self.mux_fd >= 0 {
            self.mux_fd
        } else {
            self.fallback_fd
        }
    }

    /// Reaps delivered kqueue events on macOS after underlying child fds have
    /// been drained so `poll(watch_fd())` never returns stale readiness.
    pub(super) fn drain(&self) {
        #[cfg(target_os = "macos")]
        if self.mux_fd >= 0 {
            let mut events: [libc::kevent; 8] = unsafe { std::mem::zeroed() };
            let zero = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            loop {
                let n = unsafe {
                    libc::kevent(
                        self.mux_fd,
                        std::ptr::null(),
                        0,
                        events.as_mut_ptr(),
                        events.len() as i32,
                        &zero,
                    )
                };
                if n < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break;
            }
        }
    }
}

impl Drop for WatchMux {
    fn drop(&mut self) {
        if self.mux_fd >= 0 {
            unsafe {
                let _ = libc::close(self.mux_fd);
            }
            self.mux_fd = -1;
        }
    }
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

fn execute_job(
    store: &Path,
    shared: &Shared,
    lane: usize,
    gen: u64,
    job: AgentsJob,
) -> Option<AgentsResult> {
    let stale = || shared.latest_gen[lane].load(Ordering::Acquire) != gen;
    if stale() {
        return None;
    }
    match job {
        AgentsJob::CatalogFetch { endpoint, force } => {
            let provider_id = endpoint.id.clone();
            let outcome = endpoint.catalog(store, force);
            if stale() {
                return None;
            }
            Some(AgentsResult::CatalogFetch {
                provider_id,
                outcome,
            })
        }
        AgentsJob::RefreshMatrix { view, cwd } => {
            let home = resolve_home_dir().unwrap_or_else(|_| PathBuf::from("."));
            let vault = Vault::open(store.join("vault")).ok();
            let rows =
                matrix::build_matrix_for_panel(store, cwd.as_deref(), &home, vault.as_ref(), view);
            if stale() {
                return None;
            }
            Some(AgentsResult::Matrix { view, rows })
        }
        AgentsJob::RefreshLeaderboard => {
            let rows = super::leaderboard::load_leaderboard_rows(store);
            if stale() {
                return None;
            }
            Some(AgentsResult::Leaderboard { rows })
        }
        AgentsJob::CustomRecipe { cwd } => {
            let notice = matrix::run_custom_recipe(store, cwd.as_deref());
            if stale() {
                return None;
            }
            Some(AgentsResult::CustomRecipe { notice })
        }
        AgentsJob::LoadFormMeta => {
            let harnesses = load_harnesses(store);
            if stale() {
                return None;
            }
            let providers = Endpoint::list(store);
            if stale() {
                return None;
            }
            let keys = providers::credentials(store).unwrap_or_default();
            if stale() {
                return None;
            }
            Some(AgentsResult::FormMeta {
                harnesses,
                providers,
                keys,
            })
        }
    }
}

fn panic_fallback(job_meta: &JobKindTag) -> Option<AgentsResult> {
    match job_meta {
        JobKindTag::Catalog(provider_id) => Some(AgentsResult::CatalogFetch {
            provider_id: provider_id.clone(),
            outcome: Err("Model catalog worker error.".into()),
        }),
        JobKindTag::Matrix(view) => Some(AgentsResult::Matrix {
            view: *view,
            rows: Vec::new(),
        }),
        JobKindTag::Leaderboard => Some(AgentsResult::Leaderboard { rows: Vec::new() }),
        JobKindTag::CustomRecipe => Some(AgentsResult::CustomRecipe {
            notice: "Custom recipe worker error.".into(),
        }),
        JobKindTag::FormMeta => None,
    }
}

enum JobKindTag {
    Catalog(String),
    Matrix(AgentsView),
    Leaderboard,
    CustomRecipe,
    FormMeta,
}

impl AgentsJob {
    fn tag(&self) -> JobKindTag {
        match self {
            Self::CatalogFetch { endpoint, .. } => JobKindTag::Catalog(endpoint.id.clone()),
            Self::RefreshMatrix { view, .. } => JobKindTag::Matrix(*view),
            Self::RefreshLeaderboard => JobKindTag::Leaderboard,
            Self::CustomRecipe { .. } => JobKindTag::CustomRecipe,
            Self::LoadFormMeta => JobKindTag::FormMeta,
        }
    }
}

impl AgentsWorker {
    pub(super) fn new(store: PathBuf) -> Self {
        let (wake_rx, wake_tx) = create_wake_pipe().expect("cannot create agents worker wake pipe");
        let shared = Arc::new(Shared {
            latest_gen: std::array::from_fn(|_| AtomicU64::new(0)),
            slot: (
                Mutex::new(PendingSlots {
                    pending: std::array::from_fn(|_| None),
                    shutdown: false,
                    #[cfg(test)]
                    paused: false,
                }),
                Condvar::new(),
            ),
            results: Mutex::new(std::array::from_fn(|_| None)),
            alive: AtomicBool::new(true),
            exited: Arc::new(AtomicBool::new(false)),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("backmux-agents-worker".into())
            .spawn(move || loop {
                let (lane, gen, job) = {
                    let (lock, cvar) = &worker_shared.slot;
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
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
                            if let Some(lane) = guard.pending.iter().position(Option::is_some) {
                                let (gen, job) = guard.pending[lane].take().unwrap();
                                break (lane, gen, job);
                            }
                        }
                        guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let tag = job.tag();
                let res = match catch_unwind(AssertUnwindSafe(|| {
                    execute_job(&store, &worker_shared, lane, gen, job)
                })) {
                    Ok(r) => r,
                    Err(_) => panic_fallback(&tag),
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

    pub(super) fn submit(&self, job: AgentsJob) {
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

    pub(super) fn cancel_all(&self) {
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
        let (lock, _) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        for slot in guard.pending.iter_mut() {
            *slot = None;
        }
    }

    pub(super) fn take_results(&self) -> Vec<AgentsResult> {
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

impl Drop for AgentsWorker {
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
