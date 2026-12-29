//! Job execution runtime for `TodoWorker`, running `RoDb` read-only queries
//! and `api::Host` calls off the compositor thread with per-lane staleness checks.

use super::ro_db::RoDb;
use super::worker::{TodoJob, TodoResult};
use super::TodoPanel;
use crate::api::{self, CallerScope};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub(super) struct WorkerRuntime {
    store_dir: PathBuf,
    project_root: PathBuf,
    host: Option<api::Host>,
    ro_db: RoDb,
}

impl WorkerRuntime {
    pub(super) fn new(store_dir: PathBuf, project_root: PathBuf, project_scope: String) -> Self {
        Self {
            ro_db: RoDb::new(store_dir.clone(), project_root.clone(), project_scope),
            store_dir,
            project_root,
            host: None,
        }
    }

    pub(super) fn retarget(&mut self, project_root: PathBuf, project_scope: String) {
        self.project_root = project_root.clone();
        self.host = None;
        self.ro_db.retarget(project_root, project_scope);
    }

    fn ensure_host(&mut self) -> Result<&mut api::Host, String> {
        if self.host.is_none() {
            let backmux_bin = crate::executable::resolve_installed_self_exe()?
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

    pub(super) fn run_job(
        &mut self,
        lane_gen: &AtomicU64,
        detail_loads: &AtomicUsize,
        gen: u64,
        job: TodoJob,
    ) -> Option<TodoResult> {
        let stale = || lane_gen.load(Ordering::Acquire) != gen;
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
                let status = self.call_api("todo.status", json!({ "limit": 50 })).ok();
                if stale() {
                    return None;
                }
                if !open {
                    return Some(TodoResult::Refresh {
                        open: false,
                        status,
                        issues: None,
                        detail: None,
                        leaderboard: None,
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
                let leaderboard = self
                    .call_api("persona.leaderboard", json!({ "all": true, "limit": 50 }))
                    .ok()
                    .map(|d| d["leaderboard"].as_array().cloned().unwrap_or_default());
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
                    leaderboard,
                })
            }
            TodoJob::LoadDetail { id } => {
                detail_loads.fetch_add(1, Ordering::AcqRel);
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
