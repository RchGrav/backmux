//! Canonical `project_id` resolution, local project index, and event-driven
//! Todo replication actor (`Notify`-based, zero polling loops) (#131).
use super::{failure, now, open, replicate, Journal, Result};
use crate::events::DirWatcher;
use crate::peer_mesh::session_pool;
use crate::project::Project;
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use tokio::io::unix::AsyncFd;
use tokio::sync::{watch, Notify};

struct TasksWatcherFd(DirWatcher);

impl AsRawFd for TasksWatcherFd {
    fn as_raw_fd(&self) -> RawFd {
        self.0.fd()
    }
}

static COMMIT_NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();

pub(crate) fn commit_notify() -> Arc<Notify> {
    Arc::clone(COMMIT_NOTIFY.get_or_init(|| Arc::new(Notify::new())))
}

/// Signal all subscribed replication actors that a local Todo commit landed.
pub(crate) fn notify_local_commit() {
    commit_notify().notify_waiters();
}

/// Compute a deterministic canonical `project_id` for a project root.
/// Uses the initial Git root commit hash when available so differing checkout paths
/// (`/Users/rich/backmux` vs `/home/rich/backmux`) automatically resolve identically.
pub(crate) fn derive_project_id(project_root: &Path) -> String {
    if let Ok(out) = Command::new("git")
        .args(["rev-list", "--max-parents=0", "HEAD"])
        .current_dir(project_root)
        .output()
    {
        if out.status.success() {
            if let Some(first) = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .find(|l| l.len() >= 12 && l.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return format!("git:{}", first.to_ascii_lowercase());
            }
        }
    }
    if let Some(proj) = Project::resolve(project_root) {
        return format!("scope:{}", proj.scope);
    }
    format!("path:{}", project_root.display())
}

/// Persist `<store>/projects/index.json` mapping `project_id -> local_project_root`
/// so remote `todo.sync` / `todo.cluster_rpc` calls auto-match without `--remote-cwd`.
pub(crate) fn register_project_root(store_dir: &Path, project_id: &str, project_root: &Path) {
    if store_dir.as_os_str().is_empty() || project_id.trim().is_empty() {
        return;
    }
    let dir = store_dir.join("projects");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    let idx_path = dir.join("index.json");
    let mut map: BTreeMap<String, String> = std::fs::read_to_string(&idx_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let root_str = project_root.to_string_lossy().into_owned();
    if map.get(project_id).is_some_and(|cur| cur == &root_str) {
        return;
    }
    map.insert(project_id.to_string(), root_str);
    let tmp = dir.join(format!(".index.{}.{}.tmp", std::process::id(), now()));
    if let Ok(bytes) = serde_json::to_vec_pretty(&map) {
        if let Ok(mut f) = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
        {
            if f.write_all(&bytes).is_ok() && f.sync_all().is_ok() {
                drop(f);
                let _ = std::fs::rename(&tmp, &idx_path);
            } else {
                drop(f);
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

/// Resolve a local project checkout root from `<store>/projects/index.json` by canonical `project_id`.
pub(crate) fn lookup_project_root(store_dir: &Path, project_id: &str) -> Option<PathBuf> {
    if store_dir.as_os_str().is_empty() || project_id.trim().is_empty() {
        return None;
    }
    let raw = std::fs::read_to_string(store_dir.join("projects").join("index.json")).ok()?;
    let map: BTreeMap<String, String> = serde_json::from_str(&raw).ok()?;
    map.get(project_id)
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Read or seed the canonical `project_id` persisted in `todo_sync_meta`.
pub(super) fn ensure_project_id(
    j: &Journal,
    store_dir: &Path,
    project: Option<&Project>,
) -> Result<String> {
    let existing: Option<String> = j
        .db
        .query_row(
            "SELECT project_id FROM todo_sync_meta WHERE singleton=1",
            [],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(failure)?
        .flatten()
        .filter(|s| !s.trim().is_empty());
    let pid = match existing {
        Some(p) => p,
        None => {
            let derived = project
                .map(|p| derive_project_id(&p.root))
                .unwrap_or_else(|| {
                    replicate::local_store_id(j)
                        .map(|sid| format!("store:{sid}"))
                        .unwrap_or_else(|_| "store:unknown".into())
                });
            j.db.execute(
                "UPDATE todo_sync_meta SET project_id=?1 WHERE singleton=1",
                params![derived],
            )
            .map_err(failure)?;
            derived
        }
    };
    if let Some(p) = project {
        register_project_root(store_dir, &pid, &p.root);
    }
    Ok(pid)
}

/// Spawn a cancellation-safe, event-driven replication actor that pushes local
/// Todo journal commits to all active `PeerSessionPool` peers whenever a commit
/// lands (in-process via `Notify` OR cross-process via OS `DirWatcher` on the
/// Todo store tasks directory) or a peer reconnects.
/// Registers all notifications (`enable()` + `DirWatcher`) *before* checking state.
pub(crate) fn spawn_replication_actor(
    store_dir: PathBuf,
    journal_path: PathBuf,
    project_root: PathBuf,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let commits = commit_notify();
        let peers_changed = session_pool::session_notify();
        // Arm OS directory watcher on the tasks dir BEFORE the first pass so
        // separate-process CLI writes (`backmux todo ...`) wake the web actor.
        let tasks_dir = journal_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| store_dir.join("tasks"));
        let _ = std::fs::create_dir_all(&tasks_dir);
        let _ = std::fs::set_permissions(&tasks_dir, std::fs::Permissions::from_mode(0o700));
        let mut dir_fd = DirWatcher::database_dirs(&[tasks_dir.as_path()])
            .ok()
            .filter(|w| w.fd() >= 0)
            .and_then(|w| {
                // SAFETY: `TasksWatcherFd` owns `DirWatcher`, whose fd stays valid for `AsyncFd`.
                unsafe {
                    AsyncFd::register_with_interest(
                        TasksWatcherFd(w),
                        tokio::io::Interest::READABLE,
                    )
                }
                .ok()
            });

        let mut pull_from_peers = true;
        loop {
            // Subscribe AND enable waiters BEFORE checking state or running `spawn_blocking`
            // so no `notify_waiters()` edge during the push is ever lost.
            let commit_fut = commits.notified();
            let peer_fut = peers_changed.notified();
            tokio::pin!(commit_fut);
            tokio::pin!(peer_fut);
            commit_fut.as_mut().enable();
            peer_fut.as_mut().enable();

            let mut target_peers: std::collections::BTreeSet<String> =
                session_pool::active_peer_ids().into_iter().collect();
            if let Ok(roster) = crate::peer_mesh::roster::PeerRoster::load(&store_dir) {
                for tp in roster.trusted_peers {
                    if tp.capabilities.todo_sync
                        && (tp.wss_url.is_some() || tp.ssh_target.is_some())
                    {
                        target_peers.insert(tp.node_id);
                    }
                }
            }
            if !target_peers.is_empty() {
                let s = store_dir.clone();
                let jp = journal_path.clone();
                let pr = project_root.clone();
                let do_pull = pull_from_peers;
                pull_from_peers = false;
                let _ = tokio::task::spawn_blocking(move || {
                    let proj = Project::resolve(&pr);
                    if let Ok(j) = open(&jp, false) {
                        let pid = ensure_project_id(&j, &s, proj.as_ref()).ok();
                        drop(j);
                        for peer_id in target_peers {
                            if do_pull {
                                let _ = replicate::sync_delta_with_peer_id(
                                    &s,
                                    &jp,
                                    &peer_id,
                                    pid.as_deref(),
                                );
                            } else {
                                let _ = replicate::push_delta_to_peer_id(
                                    &s,
                                    &jp,
                                    &peer_id,
                                    pid.as_deref(),
                                );
                            }
                        }
                    }
                })
                .await;
            }

            if let Some(ref mut afd) = dir_fd {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = &mut commit_fut => {}
                    _ = &mut peer_fut => {
                        pull_from_peers = true;
                    }
                    ready = afd.readable_mut() => {
                        match ready {
                            Ok(mut guard) => {
                                let changed = guard.get_inner_mut().0.drain();
                                guard.clear_ready();
                                if !changed {
                                    continue;
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(_) => {
                                dir_fd = None;
                            }
                        }
                    }
                }
            } else {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    _ = &mut commit_fut => {}
                    _ = &mut peer_fut => {
                        pull_from_peers = true;
                    }
                }
            }
        }
    })
}

/// Convenience helper for JSON payload construction with optional `project_id`.
pub(super) fn attach_project_id(mut body: Value, project_id: Option<&str>) -> Value {
    if let (Some(pid), Some(obj)) = (project_id.filter(|s| !s.is_empty()), body.as_object_mut()) {
        obj.insert("project_id".into(), json!(pid));
    }
    body
}
