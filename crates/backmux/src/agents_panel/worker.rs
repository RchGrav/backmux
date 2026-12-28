//! Single-slot latest-request background worker for `AgentsPanel`:
//! offloads Monty recipes (`refresh_matrix`, `run_custom_recipe`), 47-harness
//! `PATH` scans + `Vault::open` (`load_harnesses` / form metadata), and model
//! catalog fetches off the compositor thread with `AtomicU64` generation
//! cancellation, a non-blocking wake pipe, and clean thread `join()` on `Drop`.

use super::form::{load_harnesses, HarnessChoice};
use super::matrix::{self, AgentsView, MatrixRow};
use crate::bmux::providers::{self, Endpoint};
use crate::bmux::Model;
use crate::util::sys::resolve_home_dir;
use crate::vault::Vault;
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

pub(super) enum AgentsJob {
    CatalogFetch {
        endpoint: Endpoint,
        force: bool,
    },
    RefreshMatrix {
        view: AgentsView,
        cwd: Option<PathBuf>,
    },
    CustomRecipe {
        cwd: Option<PathBuf>,
    },
    LoadFormMeta,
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
    CustomRecipe {
        notice: String,
    },
    FormMeta {
        harnesses: Vec<HarnessChoice>,
        providers: Vec<Endpoint>,
        keys: Vec<(String, String)>,
    },
}

struct PendingSlot {
    pending: Option<(u64, AgentsJob)>,
    shutdown: bool,
}

struct Shared {
    latest_gen: AtomicU64,
    slot: (Mutex<PendingSlot>, Condvar),
    result: Mutex<Option<(u64, AgentsResult)>>,
    exited: Arc<AtomicBool>,
}

pub(super) struct AgentsWorker {
    shared: Arc<Shared>,
    wake_rx: OwnedFd,
    in_flight: bool,
    thread: Option<JoinHandle<()>>,
}

fn create_wake_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [-1; 2];
    assert_eq!(
        unsafe { libc::pipe(fds.as_mut_ptr()) },
        0,
        "cannot create agents worker wake pipe"
    );
    unsafe {
        for fd in fds {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
            let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

fn signal_wake(fd: RawFd) {
    let byte = [1u8; 1];
    let _ = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
}

fn drain_wake(fd: RawFd) {
    let mut buf = [0u8; 64];
    unsafe {
        while libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) > 0 {}
    }
}

fn execute_job(store: &Path, shared: &Shared, gen: u64, job: AgentsJob) -> Option<AgentsResult> {
    let stale = || shared.latest_gen.load(Ordering::Acquire) != gen;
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

impl AgentsWorker {
    pub(super) fn new(store: PathBuf) -> Self {
        let (wake_rx, wake_tx) = create_wake_pipe();
        let shared = Arc::new(Shared {
            latest_gen: AtomicU64::new(0),
            slot: (
                Mutex::new(PendingSlot {
                    pending: None,
                    shutdown: false,
                }),
                Condvar::new(),
            ),
            result: Mutex::new(None),
            exited: Arc::new(AtomicBool::new(false)),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("backmux-agents-worker".into())
            .spawn(move || loop {
                let (gen, job) = {
                    let (lock, cvar) = &worker_shared.slot;
                    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if guard.shutdown {
                            worker_shared.exited.store(true, Ordering::Release);
                            return;
                        }
                        if let Some(item) = guard.pending.take() {
                            break item;
                        }
                        guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                    }
                };
                if let Some(res) = execute_job(&store, &worker_shared, gen, job) {
                    let mut out = worker_shared
                        .result
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if worker_shared.latest_gen.load(Ordering::Acquire) == gen {
                        *out = Some((gen, res));
                        signal_wake(wake_tx.as_raw_fd());
                    }
                }
            })
            .ok();
        Self {
            shared,
            wake_rx,
            in_flight: false,
            thread,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.in_flight
    }

    pub(super) fn wake_fd(&self) -> RawFd {
        self.wake_rx.as_raw_fd()
    }

    pub(super) fn submit(&mut self, job: AgentsJob) {
        let gen = {
            let mut out = self.shared.result.lock().unwrap_or_else(|e| e.into_inner());
            let next = self.shared.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
            *out = None;
            drain_wake(self.wake_rx.as_raw_fd());
            next
        };
        self.in_flight = true;
        let (lock, cvar) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending = Some((gen, job));
        drop(guard);
        cvar.notify_one();
    }

    pub(super) fn cancel(&mut self) {
        {
            let mut out = self.shared.result.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.latest_gen.fetch_add(1, Ordering::AcqRel);
            *out = None;
            drain_wake(self.wake_rx.as_raw_fd());
        }
        self.in_flight = false;
        let (lock, _) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending = None;
    }

    pub(super) fn take_result(&mut self) -> Option<AgentsResult> {
        let mut out = self.shared.result.lock().unwrap_or_else(|e| e.into_inner());
        drain_wake(self.wake_rx.as_raw_fd());
        let (gen, res) = out.take()?;
        if gen == self.shared.latest_gen.load(Ordering::Acquire) {
            self.in_flight = false;
            Some(res)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(super) fn exited_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.shared.exited)
    }
}

impl Drop for AgentsWorker {
    fn drop(&mut self) {
        self.shared.latest_gen.fetch_add(1, Ordering::AcqRel);
        let (lock, cvar) = &self.shared.slot;
        {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            guard.pending = None;
        }
        cvar.notify_one();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
