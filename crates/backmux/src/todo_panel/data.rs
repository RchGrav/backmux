//! Data loading and queue filtering for the native floating Todo panel.
use super::worker::{TodoJob, TodoLane, TodoResult};
use super::{DetailSubTab, TodoPanel, ViewTab};
use serde_json::{json, Value};

const MAX_DETAIL_CACHE: usize = 64;

impl TodoPanel {
    pub fn call_api(&mut self, action: &str, args: Value, background: bool) -> Result<Value, String> {
        let host = self.ensure_host()?;
        let bg = if action == "todo.run" || background {
            Some(true)
        } else {
            None
        };
        let reply = host
            .call(action, args, bg)
            .map_err(|e| format!("{e:?}"))?;
        if reply.body["status"] == "error" {
            return Err(reply.body["error"]
                .as_str()
                .or_else(|| reply.body["message"].as_str())
                .unwrap_or("Action failed.")
                .to_string());
        }
        Ok(reply.body["data"].clone())
    }

    pub fn refresh(&mut self) {
        self.worker.submit(TodoJob::Refresh {
            open: self.open,
            filter_query: self.filter_query.clone(),
            selected_id: self.selected_id,
            tab: self.tab,
        });
    }

    pub(super) fn apply_worker_result(&mut self, res: TodoResult) -> bool {
        match res {
            TodoResult::Refresh {
                open,
                status,
                issues,
                detail,
                leaderboard,
            } => {
                self.show_cache.clear();
                self.runs_cache.clear();
                if let Some(st) = status {
                    self.status = st;
                }
                if let Some(lb) = leaderboard {
                    self.leaderboard = lb;
                }
                self.registered_projects = crate::api::projects::list_registered_projects(
                    &self.store_dir,
                    Some(&self.project_root),
                );
                let prop_src = self.status["issues"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(self.issues.as_slice());
                self.proposals.sync(&self.project_scope, prop_src);
                self.pending_updates = 0;
                if !open || !self.open {
                    return true;
                }
                if let Some(list) = issues {
                    self.issues = list;
                }
                let visible = self.current_list();
                if self
                    .selected_id
                    .is_none_or(|id| !visible.iter().any(|i| i["id"].as_i64() == Some(id)))
                {
                    self.selected_id = visible
                        .first()
                        .and_then(|i| i["id"].as_i64())
                        .or_else(|| {
                            self.review_items()
                                .first()
                                .and_then(|i| i["id"].as_i64())
                                .or_else(|| self.issues.first().and_then(|i| i["id"].as_i64()))
                        });
                    self.list_sel = 0;
                } else if let Some(id) = self.selected_id {
                    if let Some(idx) = visible.iter().position(|i| i["id"].as_i64() == Some(id)) {
                        self.list_sel = idx;
                    }
                }
                if let Some((id, show, runs)) = detail {
                    self.show_cache.insert(id, show);
                    self.runs_cache.insert(id, runs);
                }
                if let Some(id) = self.selected_id {
                    if !self.show_cache.contains_key(&id) || !self.runs_cache.contains_key(&id) {
                        self.load_detail(id);
                    }
                }
                true
            }
            TodoResult::Detail { id, show, runs } => {
                if self.show_cache.len() >= MAX_DETAIL_CACHE {
                    self.show_cache.clear();
                    self.runs_cache.clear();
                }
                if let Some(s) = show {
                    self.show_cache.insert(id, s);
                }
                if let Some(r) = runs {
                    self.runs_cache.insert(id, r);
                }
                true
            }
            TodoResult::Duplicates { issues } => {
                self.new_dups = issues;
                true
            }
            TodoResult::ReplayAt { issue_id, outcome } => {
                match outcome {
                    Ok(d) if d["available"] == true => {
                        let hdr = format!(
                            "target {} run {} · event {}ms · frame {}ms (elapsed {}ms{})",
                            d["target"].as_str().unwrap_or("?"),
                            d["run"].as_u64().unwrap_or(0),
                            d["event_time_ms"].as_i64().unwrap_or(0),
                            d["frame_time_ms"].as_i64().unwrap_or(0),
                            d["elapsed_ms"].as_u64().unwrap_or(0),
                            if d["clamped"] == true { ", clamped" } else { "" },
                        );
                        let body = d["text"].as_str().unwrap_or("");
                        self.replay_text = format!("{hdr}\n{body}");
                        self.detail_tab = DetailSubTab::Replay;
                        self.detail_scroll = 0;
                        self.message = Some((format!("Opened recording for BM-{issue_id}."), false));
                    }
                    Ok(d) => {
                        let reason = d["reason"]
                            .as_str()
                            .unwrap_or("Recording unavailable for this event.");
                        self.replay_text = reason.to_string();
                        self.detail_tab = DetailSubTab::Replay;
                        self.detail_scroll = 0;
                        self.message = Some((reason.to_string(), true));
                    }
                    Err(e) => self.message = Some((e, true)),
                }
                true
            }
            TodoResult::ReplaySearch { handle, text } => {
                if handle.is_some() {
                    self.replay_handle = handle;
                }
                self.replay_text = text;
                true
            }
            TodoResult::ReplayEdit { text } => {
                if let Some(t) = text {
                    self.replay_text = t;
                }
                true
            }
            TodoResult::Preview { outcome } => {
                match outcome {
                    Ok(prompt) => self.preview_text = prompt,
                    Err(e) => {
                        self.preview_text = None;
                        self.message = Some((e, true));
                    }
                }
                true
            }
        }
    }

    pub(super) fn sync_selection_for_view(&mut self) {
        if self.status.is_null() || (self.issues.is_empty() && self.filter_query.is_empty()) {
            self.refresh();
            return;
        }
        let visible = self.current_list();
        self.list_sel = 0;
        self.list_scroll = 0;
        self.detail_scroll = 0;
        self.selected_id = visible
            .first()
            .and_then(|i| i["id"].as_i64())
            .filter(|&v| v > 0);
        if let Some(id) = self.selected_id {
            self.ensure_detail_loaded(id);
        }
    }

    pub(super) fn ensure_detail_loaded(&mut self, id: i64) {
        if self.show_cache.contains_key(&id) && self.runs_cache.contains_key(&id) {
            return;
        }
        if self.show_cache.len() >= MAX_DETAIL_CACHE {
            self.show_cache.clear();
            self.runs_cache.clear();
        }
        self.load_detail(id);
    }

    pub(super) fn load_detail(&mut self, id: i64) {
        self.worker.submit(TodoJob::LoadDetail { id });
    }

    pub(super) fn pick_selected_id(
        tab: ViewTab,
        status: &Value,
        issues: &[Value],
        selected_id: Option<i64>,
    ) -> Option<i64> {
        let visible = Self::list_for_view(tab, status, issues);
        if let Some(id) = selected_id {
            if visible.iter().any(|i| i["id"].as_i64() == Some(id)) {
                return Some(id);
            }
        }
        visible
            .first()
            .and_then(|i| i["id"].as_i64())
            .filter(|&v| v > 0)
            .or_else(|| {
                Self::review_items_from(status, issues)
                    .first()
                    .and_then(|i| i["id"].as_i64())
            })
            .or_else(|| issues.first().and_then(|i| i["id"].as_i64()))
    }

    fn all_known_issues_from(status: &Value, issues: &[Value]) -> Vec<Value> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for src in [
            status["issues"].as_array().map(Vec::as_slice).unwrap_or(&[]),
            issues,
        ] {
            for i in src {
                if let Some(id) = i["id"].as_i64() {
                    if seen.insert(id) {
                        out.push(i.clone());
                    }
                }
            }
        }
        out
    }

    fn review_items_from(status: &Value, issues: &[Value]) -> Vec<Value> {
        Self::all_known_issues_from(status, issues)
            .into_iter()
            .filter(|i| matches!(i["state"].as_str(), Some("proposed" | "Human Review")))
            .collect()
    }

    pub(super) fn review_items(&self) -> Vec<Value> {
        Self::review_items_from(&self.status, &self.issues)
    }

    fn agent_review_items_from(status: &Value, issues: &[Value]) -> Vec<Value> {
        Self::all_known_issues_from(status, issues)
            .into_iter()
            .filter(|i| i["state"].as_str() == Some("Agent Review"))
            .collect()
    }

    fn supervisor_review_items_from(status: &Value, issues: &[Value]) -> Vec<Value> {
        Self::all_known_issues_from(status, issues)
            .into_iter()
            .filter(|i| i["state"].as_str() == Some("Supervisor Review"))
            .collect()
    }

    pub(super) fn current_list(&self) -> Vec<Value> {
        Self::list_for_view(self.tab, &self.status, &self.issues)
    }

    fn list_for_view(tab: ViewTab, status: &Value, issues: &[Value]) -> Vec<Value> {
        match tab {
            ViewTab::Today => {
                let mut out = Self::review_items_from(status, issues);
                if let Some(runs) = status["running"].as_array() {
                    for r in runs {
                        let id = r["issue_id"].as_i64().unwrap_or_default();
                        if !out.iter().any(|x| x["id"].as_i64() == Some(id)) {
                            out.push(json!({
                                "id": id,
                                "title": r["title"].as_str().unwrap_or("Active attempt"),
                                "state": "In Progress",
                                "priority": "normal",
                                "worker_host": r["worker_host"],
                            }));
                        }
                    }
                }
                for i in issues {
                    let id = i["id"].as_i64();
                    if !out.iter().any(|x| x["id"].as_i64() == id) {
                        out.push(i.clone());
                    }
                }
                out
            }
            ViewTab::Review => {
                let mut out = Self::review_items_from(status, issues);
                out.extend(Self::agent_review_items_from(status, issues));
                out.extend(Self::supervisor_review_items_from(status, issues));
                out
            }
            ViewTab::Live => status["running"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| {
                    json!({
                        "id": r["issue_id"].as_i64().unwrap_or_default(),
                        "title": r["title"].as_str().unwrap_or("Running attempt"),
                        "state": if r["disconnected"] == true { "disconnected" } else { "In Progress" },
                        "worker_host": r["worker_host"],
                        "attempt": r["attempt"],
                    })
                })
                .collect(),
            ViewTab::Issues => issues.to_vec(),
            ViewTab::History => status["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    json!({
                        "id": c["id"].as_i64().unwrap_or_default(),
                        "title": format!("{} · {}", c["action"].as_str().unwrap_or(""), c["state"].as_str().unwrap_or("")),
                        "state": c["state"].as_str().unwrap_or(""),
                        "time_utc": c["time_utc"].as_str().unwrap_or(""),
                    })
                })
                .collect(),
            ViewTab::Ops => vec![json!({
                "id": 0,
                "title": "Supervisor & workflow",
                "state": if status["supervisor"]["active"] == true { "running" } else { "inactive" },
            })],
        }
    }

    pub(super) fn search_duplicates(&mut self) {
        let q = self.new_title.trim().to_string();
        if q.len() < 3 {
            self.new_dups.clear();
            self.worker.cancel_lane(TodoLane::Duplicates);
            return;
        }
        self.worker.submit(TodoJob::SearchDuplicates { query: q });
    }
}
