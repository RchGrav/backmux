//! Operator actions executed by the native floating Todo panel.
use super::worker::TodoJob;
use super::{EditorMode, TodoAction, TodoPanel};
use serde_json::json;

impl TodoPanel {
    pub(super) fn draft_key(issue_id: i64, action: &str) -> String {
        format!("{issue_id}:{action}")
    }

    pub(super) fn open_feedback(&mut self, issue_id: i64, action: &str, revision: i64, is_fix: bool) {
        self.editor = EditorMode::Feedback {
            issue_id,
            action: action.to_string(),
            revision,
            is_fix,
        };
        self.message = None;
    }

    pub(super) fn submit_feedback(&mut self) -> TodoAction {
        let EditorMode::Feedback {
            issue_id,
            action,
            revision,
            is_fix,
        } = self.editor.clone()
        else {
            return TodoAction::None;
        };
        let key = Self::draft_key(issue_id, &action);
        let note = self.drafts.get(&key).cloned().unwrap_or_default();
        let trimmed = note.trim();
        if !is_fix && action != "approve" && trimmed.is_empty() {
            self.message = Some(("Enter a short reason before submitting.".into(), true));
            return TodoAction::Redraw;
        }
        if is_fix && action == "rework" {
            let already = self.partial_rework.get(&issue_id).copied().unwrap_or(false);
            if !already && trimmed.is_empty() {
                self.message = Some(("Enter feedback before requesting rework.".into(), true));
                return TodoAction::Redraw;
            }
            if !already {
                if let Err(e) = self.call_api(
                    "todo.update",
                    json!({ "id": issue_id, "action": "comment", "note": trimmed }),
                    false,
                ) {
                    self.message = Some((e, true));
                    return TodoAction::Redraw;
                }
                self.partial_rework.insert(issue_id, true);
            }
            if let Err(e) = self.call_api(
                "todo.update",
                json!({ "id": issue_id, "action": "state", "state": "Rework" }),
                false,
            ) {
                self.message = Some((
                    format!("{e} Feedback was saved; retry moves BM-{issue_id} to Rework."),
                    true,
                ));
                return TodoAction::Redraw;
            }
            self.partial_rework.remove(&issue_id);
            self.drafts.remove(&key);
            self.editor = EditorMode::None;
            self.message = Some((format!("Requested rework on BM-{issue_id}."), false));
            self.refresh();
            return TodoAction::Redraw;
        }

        // Proposal decision: revalidate exact revision before submitting.
        let fresh = match self.call_api("issue.show", json!({ "id": issue_id }), false) {
            Ok(d) => d,
            Err(e) => {
                self.message = Some((e, true));
                return TodoAction::Redraw;
            }
        };
        let fresh_rev = fresh["issue"]["revision"]
            .as_i64()
            .or_else(|| fresh["revision"].as_i64())
            .unwrap_or(0);
        if fresh_rev != revision {
            self.show_cache.insert(issue_id, fresh);
            self.editor = EditorMode::None;
            self.message = Some((
                format!(
                    "Proposal changed (rev {revision} -> rev {fresh_rev}). Review new revision; draft preserved."
                ),
                true,
            ));
            return TodoAction::Redraw;
        }
        let mut args = json!({
            "id": issue_id,
            "action": action,
            "revision": revision,
        });
        if !trimmed.is_empty() {
            args["note"] = json!(trimmed);
        }
        match self.call_api("issue.update", args, false) {
            Ok(_) => {
                self.drafts.remove(&key);
                self.editor = EditorMode::None;
                self.message = Some((format!("Recorded '{action}' on BM-{issue_id} (rev {revision})."), false));
                self.refresh();
            }
            Err(e) => self.message = Some((e, true)),
        }
        TodoAction::Redraw
    }

    pub(super) fn approve_selected_proposal(&mut self) -> TodoAction {
        let Some(id) = self.selected_id else {
            return TodoAction::None;
        };
        let rev = self
            .show_cache
            .get(&id)
            .and_then(|s| s["issue"]["revision"].as_i64().or_else(|| s["revision"].as_i64()))
            .unwrap_or(0);
        let fresh = match self.call_api("issue.show", json!({ "id": id }), false) {
            Ok(d) => d,
            Err(e) => {
                self.message = Some((e, true));
                return TodoAction::Redraw;
            }
        };
        let fresh_rev = fresh["issue"]["revision"]
            .as_i64()
            .or_else(|| fresh["revision"].as_i64())
            .unwrap_or(0);
        if fresh_rev != rev {
            self.show_cache.insert(id, fresh);
            self.message = Some((
                format!("Stale revision (rev {rev} -> rev {fresh_rev}). Review the updated proposal first."),
                true,
            ));
            return TodoAction::Redraw;
        }
        match self.call_api(
            "issue.update",
            json!({ "id": id, "action": "approve", "revision": rev }),
            false,
        ) {
            Ok(_) => {
                self.message = Some((format!("Approved BM-{id} (rev {rev})."), false));
                self.refresh();
            }
            Err(e) => self.message = Some((e, true)),
        }
        TodoAction::Redraw
    }

    pub(super) fn approve_selected_merge(&mut self) -> TodoAction {
        let Some(id) = self.selected_id else {
            return TodoAction::None;
        };
        match self.call_api(
            "todo.update",
            json!({ "id": id, "action": "state", "state": "Merging" }),
            false,
        ) {
            Ok(_) => {
                self.message = Some((
                    format!("Moved BM-{id} to Merging (worker handles landing)."),
                    false,
                ));
                self.refresh();
            }
            Err(e) => self.message = Some((e, true)),
        }
        TodoAction::Redraw
    }

    pub(super) fn escalate_selected_human_review(&mut self) -> TodoAction {
        let Some(id) = self.selected_id else {
            return TodoAction::None;
        };
        match self.call_api(
            "todo.update",
            json!({ "id": id, "action": "state", "state": "Human Review" }),
            false,
        ) {
            Ok(_) => {
                self.message = Some((format!("Moved BM-{id} to Human Review."), false));
                self.refresh();
            }
            Err(e) => self.message = Some((e, true)),
        }
        TodoAction::Redraw
    }

    pub(super) fn submit_new_issue(&mut self) -> TodoAction {
        let title = self.new_title.trim().to_string();
        if title.is_empty() {
            self.message = Some(("Enter a title before creating a ticket.".into(), true));
            return TodoAction::Redraw;
        }
        let prio = ["normal", "high", "critical", "low"][self.new_priority % 4];
        let dest = if self.new_dest_backlog { "Backlog" } else { "Todo" };
        let mut args = json!({
            "title": title,
            "priority": prio,
            "state": dest,
        });
        let note_trimmed = self.new_note.trim();
        if !note_trimmed.is_empty() {
            args["note"] = json!(note_trimmed);
        }
        if let Ok(b) = self.new_blocked_by.trim().parse::<i64>() {
            args["blockedBy"] = json!(b);
        }
        match self.call_api("todo.create", args, false) {
            Ok(data) => {
                let id = data["issue"]["id"]
            .as_i64()
            .or_else(|| data["id"].as_i64())
            .unwrap_or_default();
                self.new_title.clear();
                self.new_note.clear();
                self.new_blocked_by.clear();
                self.new_dups.clear();
                self.editor = EditorMode::None;
                self.selected_id = (id > 0).then_some(id);
                self.message = Some((format!("Created BM-{id} in {dest}."), false));
                self.refresh();
            }
            Err(e) => self.message = Some((e, true)),
        }
        TodoAction::Redraw
    }

    pub(super) fn run_replay_search(&mut self) -> TodoAction {
        let EditorMode::ReplaySearch { target } = self.editor.clone() else {
            return TodoAction::None;
        };
        let q = self.replay_query.trim().to_string();
        if target.is_empty() || q.is_empty() {
            self.message = Some(("Target ID and query are required.".into(), true));
            return TodoAction::Redraw;
        }
        self.replay_text = "Searching recording…".into();
        self.worker
            .submit(TodoJob::ReplaySearch { target, query: q });
        TodoAction::Redraw
    }

    pub(super) fn replay_edit(&mut self, command: &str) -> TodoAction {
        let Some(handle) = self.replay_handle.clone() else {
            return TodoAction::None;
        };
        self.replay_text = "Updating recording search…".into();
        self.worker.submit(TodoJob::ReplayEdit {
            handle,
            command: command.to_string(),
        });
        TodoAction::Redraw
    }

    pub(super) fn open_replay_at(
        &mut self,
        event_seq: Option<i64>,
        run: Option<i64>,
        time_ms: Option<i64>,
    ) -> TodoAction {
        let Some(issue_id) = self.selected_id else {
            return TodoAction::None;
        };
        self.detail_tab = super::DetailSubTab::Replay;
        self.detail_scroll = 0;
        self.replay_text = "Loading recording…".into();
        self.worker.submit(TodoJob::OpenReplayAt {
            issue_id,
            event_seq,
            run,
            time_ms,
        });
        TodoAction::Redraw
    }

    pub(super) fn trigger_action(&mut self, action: &str) -> TodoAction {
        match action {
            "new" => {
                self.editor = EditorMode::NewIssue { field: 0 };
                self.message = None;
                TodoAction::Redraw
            }
            "search" => {
                self.editor = EditorMode::Search;
                TodoAction::Redraw
            }
            "mark_seen" => {
                self.baseline_ms = super::now_ms();
                self.message = Some(("Reading baseline updated locally.".into(), false));
                TodoAction::Redraw
            }
            "expand" => TodoAction::Geom(super::TodoGeomOp::ExpandToggle),
            "compact" => TodoAction::Geom(super::TodoGeomOp::CompactToggle),
            "approve" => self.approve_selected_proposal(),
            "approve_merge" => self.approve_selected_merge(),
            "human_review" => self.escalate_selected_human_review(),
            "rework" => {
                if let Some(id) = self.selected_id {
                    self.open_feedback(id, "rework", 0, true);
                }
                TodoAction::Redraw
            }
            "revise" | "needs-info" | "defer" | "reject" => {
                if let Some(id) = self.selected_id {
                    let rev = self
                        .show_cache
                        .get(&id)
                        .and_then(|s| {
                            s["issue"]["revision"]
                                .as_i64()
                                .or_else(|| s["revision"].as_i64())
                        })
                        .unwrap_or(0);
                    self.open_feedback(id, action, rev, false);
                }
                TodoAction::Redraw
            }
            "preview" => {
                if let Some(issue_id) = self.selected_id {
                    self.preview_text = Some("Loading prompt preview…".into());
                    self.worker.submit(TodoJob::Preview { issue_id });
                }
                TodoAction::Redraw
            }
            "sup_start" => {
                match self.call_api("todo.run", json!({}), true) {
                    Ok(_) => self.message = Some(("Supervisor start requested.".into(), false)),
                    Err(e) => self.message = Some((e, true)),
                }
                self.refresh();
                TodoAction::Redraw
            }
            "sup_stop" => {
                match self.call_api("todo.stop", json!({}), false) {
                    Ok(_) => self.message = Some(("Supervisor stop requested.".into(), false)),
                    Err(e) => self.message = Some((e, true)),
                }
                self.refresh();
                TodoAction::Redraw
            }
            "replay_exclude" => self.replay_edit("exclude"),
            "replay_undo" => self.replay_edit("undo"),
            "apply_updates" => {
                self.refresh();
                TodoAction::Redraw
            }
            _ => TodoAction::None,
        }
    }
}
