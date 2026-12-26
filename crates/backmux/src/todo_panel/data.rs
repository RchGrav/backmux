//! Data loading and queue filtering for the native floating Todo panel.
use super::{TodoPanel, ViewTab};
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
        self.show_cache.clear();
        self.runs_cache.clear();
        if let Ok(st) = self.call_api("todo.status", json!({ "limit": 50 }), false) {
            self.status = st;
        }
        let prop_src = self.status["issues"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(self.issues.as_slice());
        self.proposals.sync(&self.project_scope, prop_src);
        self.pending_updates = 0;
        if !self.open {
            return;
        }

        let mut args = json!({ "state": "open", "limit": 50 });
        if !self.filter_query.trim().is_empty() {
            args["query"] = json!(self.filter_query.trim());
        }
        if let Ok(ls) = self.call_api("todo.list", args, false) {
            self.issues = ls["issues"].as_array().cloned().unwrap_or_default();
        }

        let visible = self.current_list();
        if self
            .selected_id
            .is_none_or(|id| !visible.iter().any(|i| i["id"].as_i64() == Some(id)))
        {
            self.selected_id = visible.first().and_then(|i| i["id"].as_i64()).or_else(|| {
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

        if let Some(id) = self.selected_id {
            self.load_detail(id);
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
        if let Ok(show) = self.call_api("todo.show", json!({ "id": id }), false) {
            self.show_cache.insert(id, show);
        }
        if let Ok(runs) = self.call_api("todo.runs", json!({ "id": id }), false) {
            let list = runs["runs"].as_array().cloned().unwrap_or_default();
            self.runs_cache.insert(id, list);
        }
    }

    fn all_known_issues(&self) -> Vec<Value> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for src in [
            self.status["issues"].as_array().map(Vec::as_slice).unwrap_or(&[]),
            self.issues.as_slice(),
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

    pub(super) fn review_items(&self) -> Vec<Value> {
        self.all_known_issues()
            .into_iter()
            .filter(|i| matches!(i["state"].as_str(), Some("proposed" | "Human Review")))
            .collect()
    }

    pub(super) fn agent_review_items(&self) -> Vec<Value> {
        self.all_known_issues()
            .into_iter()
            .filter(|i| i["state"].as_str() == Some("Agent Review"))
            .collect()
    }

    pub(super) fn supervisor_review_items(&self) -> Vec<Value> {
        self.all_known_issues()
            .into_iter()
            .filter(|i| i["state"].as_str() == Some("Supervisor Review"))
            .collect()
    }

    pub(super) fn current_list(&self) -> Vec<Value> {
        match self.tab {
            ViewTab::Today => {
                let mut out = self.review_items();
                if let Some(runs) = self.status["running"].as_array() {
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
                for i in &self.issues {
                    let id = i["id"].as_i64();
                    if !out.iter().any(|x| x["id"].as_i64() == id) {
                        out.push(i.clone());
                    }
                }
                out
            }
            ViewTab::Review => {
                let mut out = self.review_items();
                out.extend(self.agent_review_items());
                out.extend(self.supervisor_review_items());
                out
            }
            ViewTab::Live => self.status["running"]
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
            ViewTab::Issues => self.issues.clone(),
            ViewTab::History => self.status["changes"]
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
                "state": if self.status["supervisor"]["active"] == true { "running" } else { "inactive" },
            })],
        }
    }

    pub(super) fn search_duplicates(&mut self) {
        let q = self.new_title.trim().to_string();
        if q.len() < 3 {
            self.new_dups.clear();
            return;
        }
        if let Ok(res) = self.call_api("todo.list", json!({ "state": "all", "query": q, "limit": 5 }), false) {
            self.new_dups = res["issues"].as_array().cloned().unwrap_or_default();
        }
    }
}
