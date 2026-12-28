//! Single-slot latest-selection background worker for `TodoPanel` with
//! `AtomicU64` generation cancellation, a non-blocking wake pipe, a persistent
//! read-only SQLite connection for fast detail/duplicate queries, and clean
//! thread `join()` on `Drop`.

use super::ro_db::RoDb;
use super::{TodoPanel, ViewTab};
use crate::api::{self, CallerScope};
use serde_json::{json, Value};
use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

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

#[derive(Debug)]
pub(super) enum TodoResult {
    Refresh {
        open: bool,
        status: Option<Value>,
        issues: Option<Vec<Value>>,
        detail: Option<(i64, Value, Vec<Value>)>,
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

struct PendingSlot {
    pending: Option<(u64, TodoJob)>,
    shutdown: bool,
    #[cfg(test)]
    paused: bool,
}

struct Shared {
    latest_gen: AtomicU64,
    slot: (Mutex<PendingSlot>, Condvar),
    result: Mutex<Option<(u64, TodoResult)>>,
    detail_loads: AtomicUsize,
    exited: Arc<AtomicBool>,
}

pub(super) struct TodoWorker {
    shared: Arc<Shared>,
    wake_rx: OwnedFd,
    thread: Option<JoinHandle<()>>,
}

struct WorkerRuntime {
    store_dir: PathBuf,
    project_root: PathBuf,
    host: Option<api::Host>,
    ro_db: RoDb,
}

impl WorkerRuntime {
    fn ensure_host(&mut self) -> Result<&mut api::Host, String> {
        if self.host.is_none() {
            let backmux_bin = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .display()
                .to_string();
            let cfg = api::Config {
                session_id: "mux-todo-worker".into(),
                store_dir: self.store_dir.clone(),
                vault_path: Some(self.store_dir.join("vault")),
                control: true,
                verbs: vec![
                    "acp".into(),
                    "manager".into(),
                    "run".into(),
                    "stop".into(),
                    "send".into(),
                ],
                backmux_bin,
                caller: CallerScope {
                    operator: true,
                    local_account: true,
                    cwd: Some(self.project_root.clone()),
                    ..Default::default()
                },
                ..Default::default()
            };
            self.host = Some(api::Host::open(cfg).map_err(|e| e.to_string())?);
        }
        Ok(self.host.as_mut().unwrap())
    }

    fn call_api(&mut self, action: &str, args: Value) -> Result<Value, String> {
        let host = self.ensure_host()?;
        let reply = host.call(action, args, None).map_err(|e| format!("{e:?}"))?;
        if reply.body["status"] == "error" {
            return Err(reply.body["error"]
                .as_str()
                .or_else(|| reply.body["message"].as_str())
                .unwrap_or("Action failed.")
                .to_string());
        }
        Ok(reply.body["data"].clone())
    }

    fn load_detail(&mut self, id: i64) -> (Option<Value>, Option<Vec<Value>>) {
        if let Some((show, runs)) = self.ro_db.load_detail(id) {
            return (Some(show), Some(runs));
        }
        let show = self.call_api("todo.show", json!({ "id": id })).ok();
        let runs = self
            .call_api("todo.runs", json!({ "id": id }))
            .ok()
            .map(|r| r["runs"].as_array().cloned().unwrap_or_default());
        (show, runs)
    }

    fn run_job(&mut self, shared: &Shared, gen: u64, job: TodoJob) -> Option<TodoResult> {
        let stale = || shared.latest_gen.load(Ordering::Acquire) != gen;
        if stale() {
            return None;
        }
        match job {
            TodoJob::Refresh {
                open,
                filter_query,
                selected_id,
                tab,
            } => {
                let status = self
                    .call_api("todo.status", json!({ "limit": 50 }))
                    .ok();
                if stale() {
                    return None;
                }
                if !open {
                    return Some(TodoResult::Refresh {
                        open: false,
                        status,
                        issues: None,
                        detail: None,
                    });
                }
                let mut args = json!({ "state": "open", "limit": 50 });
                if !filter_query.trim().is_empty() {
                    args["query"] = json!(filter_query.trim());
                }
                let issues = self
                    .call_api("todo.list", args)
                    .ok()
                    .map(|ls| ls["issues"].as_array().cloned().unwrap_or_default());
                if stale() {
                    return None;
                }
                let st_val = status.as_ref().unwrap_or(&Value::Null);
                let iss_slice = issues.as_deref().unwrap_or(&[]);
                let target_id =
                    TodoPanel::pick_selected_id(tab, st_val, iss_slice, selected_id);
                let detail = if let Some(id) = target_id {
                    let (show, runs) = self.load_detail(id);
                    if stale() {
                        return None;
                    }
                    match (show, runs) {
                        (Some(s), Some(r)) => Some((id, s, r)),
                        _ => None,
                    }
                } else {
                    None
                };
                Some(TodoResult::Refresh {
                    open: true,
                    status,
                    issues,
                    detail,
                })
            }
            TodoJob::LoadDetail { id } => {
                shared.detail_loads.fetch_add(1, Ordering::AcqRel);
                let (show, runs) = self.load_detail(id);
                if stale() {
                    return None;
                }
                Some(TodoResult::Detail { id, show, runs })
            }
            TodoJob::SearchDuplicates { query } => {
                let issues = self
                    .ro_db
                    .search_duplicates(&query)
                    .or_else(|| {
                        self.call_api(
                            "todo.list",
                            json!({ "state": "all", "query": query, "limit": 5 }),
                        )
                        .ok()
                        .map(|r| r["issues"].as_array().cloned().unwrap_or_default())
                    })
                    .unwrap_or_default();
                if stale() {
                    return None;
                }
                Some(TodoResult::Duplicates { issues })
            }
            TodoJob::OpenReplayAt {
                issue_id,
                event_seq,
                run,
                time_ms,
            } => {
                let mut args =
                    json!({ "id": issue_id, "format": "text", "cols": 80, "rows": 24 });
                if let Some(seq) = event_seq {
                    args["event_seq"] = json!(seq);
                }
                if let Some(r) = run {
                    args["run"] = json!(r);
                }
                if let Some(ms) = time_ms {
                    args["time_ms"] = json!(ms);
                }
                let outcome = self.call_api("todo.replay", args);
                if stale() {
                    return None;
                }
                Some(TodoResult::ReplayAt { issue_id, outcome })
            }
            TodoJob::ReplaySearch { target, query } => {
                let opened = self.call_api(
                    "recording.search.open",
                    json!({ "target": target, "query": query, "height": 24 }),
                );
                if stale() {
                    return None;
                }
                match opened {
                    Ok(d) => {
                        let h = d["id"].as_str().unwrap_or_default().to_string();
                        let text = match self.call_api(
                            "recording.search.read",
                            json!({ "id": h, "cursor": "0", "wait_ms": 1500, "until": "complete" }),
                        ) {
                            Ok(rd) => serde_json::to_string_pretty(&rd).unwrap_or_default(),
                            Err(e) => e,
                        };
                        if stale() {
                            return None;
                        }
                        Some(TodoResult::ReplaySearch {
                            handle: Some(h),
                            text,
                        })
                    }
                    Err(e) => Some(TodoResult::ReplaySearch {
                        handle: None,
                        text: e,
                    }),
                }
            }
            TodoJob::ReplayEdit { handle, command } => {
                let _ = self.call_api(
                    "recording.search.edit",
                    json!({ "id": handle, "command": command }),
                );
                if stale() {
                    return None;
                }
                let text = self
                    .call_api(
                        "recording.search.read",
                        json!({ "id": handle, "cursor": "0", "wait_ms": 1000 }),
                    )
                    .ok()
                    .map(|rd| serde_json::to_string_pretty(&rd).unwrap_or_default());
                if stale() {
                    return None;
                }
                Some(TodoResult::ReplayEdit { text })
            }
            TodoJob::Preview { issue_id } => {
                let outcome = self
                    .call_api("todo.preview", json!({ "id": issue_id }))
                    .map(|d| d["prompt"].as_str().map(String::from));
                if stale() {
                    return None;
                }
                Some(TodoResult::Preview { outcome })
            }
        }
    }
}

fn create_wake_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [-1; 2];
    assert_eq!(
        unsafe { libc::pipe(fds.as_mut_ptr()) },
        0,
        "cannot create todo worker wake pipe"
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

impl TodoWorker {
    pub(super) fn new(store_dir: PathBuf, project_root: PathBuf, project_scope: String) -> Self {
        let (wake_rx, wake_tx) = create_wake_pipe();
        let shared = Arc::new(Shared {
            latest_gen: AtomicU64::new(0),
            slot: (
                Mutex::new(PendingSlot {
                    pending: None,
                    shutdown: false,
                    #[cfg(test)]
                    paused: false,
                }),
                Condvar::new(),
            ),
            result: Mutex::new(None),
            detail_loads: AtomicUsize::new(0),
            exited: Arc::new(AtomicBool::new(false)),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("backmux-todo-worker".into())
            .spawn(move || {
                let mut rt = WorkerRuntime {
                    ro_db: RoDb::new(&store_dir, &project_scope),
                    store_dir,
                    project_root,
                    host: None,
                };
                loop {
                    let (gen, job) = {
                        let (lock, cvar) = &worker_shared.slot;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        loop {
                            if guard.shutdown {
                                worker_shared.exited.store(true, Ordering::Release);
                                return;
                            }
                            #[cfg(test)]
                            let can_take = !guard.paused && guard.pending.is_some();
                            #[cfg(not(test))]
                            let can_take = guard.pending.is_some();
                            if can_take {
                                break guard.pending.take().unwrap();
                            }
                            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    if let Some(res) = rt.run_job(&worker_shared, gen, job) {
                        let mut out = worker_shared
                            .result
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if worker_shared.latest_gen.load(Ordering::Acquire) == gen {
                            *out = Some((gen, res));
                            signal_wake(wake_tx.as_raw_fd());
                        }
                    }
                }
            })
            .ok();
        Self {
            shared,
            wake_rx,
            thread,
        }
    }

    pub(super) fn wake_fd(&self) -> RawFd {
        self.wake_rx.as_raw_fd()
    }

    pub(super) fn submit(&self, job: TodoJob) {
        let gen = {
            let mut out = self.shared.result.lock().unwrap_or_else(|e| e.into_inner());
            let next = self.shared.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
            *out = None;
            drain_wake(self.wake_rx.as_raw_fd());
            next
        };
        let (lock, cvar) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending = Some((gen, job));
        drop(guard);
        cvar.notify_one();
    }

    pub(super) fn cancel(&self) {
        {
            let mut out = self.shared.result.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.latest_gen.fetch_add(1, Ordering::AcqRel);
            *out = None;
            drain_wake(self.wake_rx.as_raw_fd());
        }
        let (lock, _) = &self.shared.slot;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        guard.pending = None;
    }

    pub(super) fn take_result(&self) -> Option<TodoResult> {
        let mut out = self.shared.result.lock().unwrap_or_else(|e| e.into_inner());
        drain_wake(self.wake_rx.as_raw_fd());
        let (gen, res) = out.take()?;
        (gen == self.shared.latest_gen.load(Ordering::Acquire)).then_some(res)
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
        self.shared.latest_gen.fetch_add(1, Ordering::AcqRel);
        let (lock, cvar) = &self.shared.slot;
        {
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            guard.pending = None;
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
