//! Live multi-project switcher (`P` / clickable header badge), in-panel project
//! registration, and Ops Agent Economy Leaderboard rendering for `TodoPanel` (#159).
use super::render::{clip, pad_clip, push_span};
use super::{
    EditorMode, FocusPane, HitTarget, TodoAction, TodoPanel, TodoSpan, ROLE_ACCENT, ROLE_ADDED,
    ROLE_DIM, ROLE_ERR, ROLE_HUNK, ROLE_KEY, ROLE_NORMAL, ROLE_OK, ROLE_SELECTED, ROLE_WARN,
};
use crate::api::projects::{
    add_registered_project, list_registered_projects, register_project_in_index,
};
use crate::project::Project;
use serde_json::Value;
use std::path::PathBuf;
use unicode_width::UnicodeWidthStr;

impl TodoPanel {
    /// Switch the floating Todo panel live in-place to `new_root`, retargeting
    /// `TodoWorker` (`RoDb`), resetting `Host`, clearing per-project caches,
    /// re-arming `DirWatcher`, and triggering an asynchronous `refresh()`.
    pub fn switch_project(&mut self, new_root: PathBuf) {
        let resolved = Project::resolve(&new_root);
        let canon_root = resolved
            .as_ref()
            .map(|p| p.root.clone())
            .or_else(|| new_root.canonicalize().ok())
            .unwrap_or(new_root);
        if let Some(proj) = &resolved {
            if !self.store_dir.as_os_str().is_empty() && self.store_dir.exists() {
                let _ = register_project_in_index(&self.store_dir, proj);
            }
        }
        self.project_name = resolved
            .as_ref()
            .map(|p| p.display_name())
            .unwrap_or_else(|| {
                canon_root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("project")
                    .to_string()
            });
        self.project_scope = resolved
            .as_ref()
            .map(|p| p.scope.clone())
            .unwrap_or_else(|| canon_root.display().to_string());
        self.integration_branch = Project::integration_branch(&canon_root)
            .ok()
            .flatten()
            .unwrap_or_else(|| "dev".into());
        self.project_root = canon_root;
        self.host = None;

        self.selected_id = None;
        self.list_sel = 0;
        self.list_scroll = 0;
        self.detail_scroll = 0;
        self.narrow_detail = false;
        self.focus = FocusPane::List;
        self.status = Value::Null;
        self.issues.clear();
        self.show_cache.clear();
        self.runs_cache.clear();
        self.new_dups.clear();
        self.preview_text = None;
        self.replay_handle = None;
        self.replay_text.clear();
        self.pending_updates = 0;
        self.editor = EditorMode::None;

        self.worker
            .retarget(self.project_root.clone(), self.project_scope.clone());
        self.arm_watchers();
        self.registered_projects =
            list_registered_projects(&self.store_dir, Some(&self.project_root));
        self.refresh();
    }

    pub fn active_project_root(&self) -> &std::path::Path {
        &self.project_root
    }

    pub fn active_project_name(&self) -> &str {
        &self.project_name
    }

    pub(super) fn open_project_switcher(&mut self) -> TodoAction {
        self.registered_projects =
            list_registered_projects(&self.store_dir, Some(&self.project_root));
        let selected = self
            .registered_projects
            .iter()
            .position(|p| p.active)
            .unwrap_or(0);
        self.message = None;
        self.editor = EditorMode::ProjectSwitcher {
            selected,
            adding: false,
            input: String::new(),
        };
        TodoAction::Redraw
    }

    pub(super) fn start_project_add_prompt(&mut self) -> TodoAction {
        if self.registered_projects.is_empty() {
            self.registered_projects =
                list_registered_projects(&self.store_dir, Some(&self.project_root));
        }
        let selected = match &self.editor {
            EditorMode::ProjectSwitcher { selected, .. } => *selected,
            _ => self
                .registered_projects
                .iter()
                .position(|p| p.active)
                .unwrap_or(0),
        };
        self.message = None;
        self.editor = EditorMode::ProjectSwitcher {
            selected,
            adding: true,
            input: String::new(),
        };
        TodoAction::Redraw
    }

    pub(super) fn select_project_index(&mut self, idx: usize) -> TodoAction {
        let Some(entry) = self.registered_projects.get(idx).cloned() else {
            return TodoAction::None;
        };
        let label = entry.name.clone();
        self.switch_project(entry.root);
        self.message = Some((format!("Switched to project {label}."), false));
        TodoAction::Redraw
    }

    pub(super) fn handle_project_switcher_key(&mut self, key: &[u8]) -> TodoAction {
        let EditorMode::ProjectSwitcher {
            mut selected,
            adding,
            mut input,
        } = self.editor.clone()
        else {
            return TodoAction::None;
        };

        if adding {
            match key {
                b"\x1b" => {
                    self.message = None;
                    self.editor = EditorMode::ProjectSwitcher {
                        selected,
                        adding: false,
                        input: String::new(),
                    };
                    return TodoAction::Redraw;
                }
                b"\r" | b"\n" => {
                    let trimmed = input.trim().to_string();
                    if trimmed.is_empty() {
                        self.message =
                            Some(("Enter an existing directory path to register.".into(), true));
                        return TodoAction::Redraw;
                    }
                    match add_registered_project(
                        &self.store_dir,
                        &trimmed,
                        Some(&self.project_root),
                    ) {
                        Ok(entry) => {
                            let label = entry.name.clone();
                            self.switch_project(entry.root);
                            self.message = Some((
                                format!("Registered and switched to project {label}."),
                                false,
                            ));
                        }
                        Err(reply) => {
                            let msg = reply.body["error"]["message"]
                                .as_str()
                                .unwrap_or("Cannot register project directory.")
                                .to_string();
                            self.message = Some((msg, true));
                        }
                    }
                    return TodoAction::Redraw;
                }
                b"\x7f" | b"\x08" => {
                    input.pop();
                    self.editor = EditorMode::ProjectSwitcher {
                        selected,
                        adding: true,
                        input,
                    };
                    return TodoAction::Redraw;
                }
                _ => {
                    if let Ok(text) = std::str::from_utf8(key) {
                        if text.chars().all(|c| !c.is_control()) {
                            input.push_str(text);
                            self.editor = EditorMode::ProjectSwitcher {
                                selected,
                                adding: true,
                                input,
                            };
                            return TodoAction::Redraw;
                        }
                    }
                    return TodoAction::None;
                }
            }
        }

        let len = self.registered_projects.len();
        match key {
            b"\x1b" | b"q" | b"P" => {
                self.editor = EditorMode::None;
                TodoAction::Redraw
            }
            b"+" | b"a" => self.start_project_add_prompt(),
            b"\x1b[A" | b"k" => {
                if len > 0 {
                    selected = selected.saturating_sub(1);
                    self.editor = EditorMode::ProjectSwitcher {
                        selected,
                        adding: false,
                        input,
                    };
                }
                TodoAction::Redraw
            }
            b"\x1b[B" | b"j" => {
                if len > 0 {
                    selected = (selected + 1).min(len - 1);
                    self.editor = EditorMode::ProjectSwitcher {
                        selected,
                        adding: false,
                        input,
                    };
                }
                TodoAction::Redraw
            }
            b"\r" | b"\n" => self.select_project_index(selected),
            _ => TodoAction::None,
        }
    }

    pub(super) fn render_project_switcher(
        &self,
        spans: &mut Vec<TodoSpan>,
        body_rows: usize,
        body_cols: usize,
    ) -> (i16, i16, bool) {
        let EditorMode::ProjectSwitcher {
            selected,
            adding,
            ref input,
        } = self.editor
        else {
            return (0, 0, false);
        };

        if adding {
            push_span(
                spans,
                0,
                clip(
                    "Register Project Directory (Enter add & switch, Esc back)",
                    body_cols,
                ),
                ROLE_ACCENT,
                None,
            );
            push_span(
                spans,
                2,
                clip(&format!("Path: {input}"), body_cols),
                ROLE_NORMAL,
                None,
            );
            push_span(
                spans,
                3,
                clip(
                    "Tip: accepts absolute paths or ~/repo; tickets stay isolated per project.",
                    body_cols,
                ),
                ROLE_DIM,
                None,
            );
            if let Some((msg, is_err)) = &self.message {
                push_span(
                    spans,
                    5,
                    clip(msg, body_cols),
                    if *is_err { ROLE_ERR } else { ROLE_OK },
                    None,
                );
            }
            let cx = (6 + input.width()).min(body_cols.saturating_sub(1)) as i16;
            return (2, cx, true);
        }

        push_span(
            spans,
            0,
            clip(
                "Switch Active Project (↑/↓ select, Enter switch, +/a add path, Esc close)",
                body_cols,
            ),
            ROLE_ACCENT,
            None,
        );
        push_span(
            spans,
            1,
            clip("[+ Add project directory]", body_cols),
            ROLE_ADDED,
            Some(HitTarget::Action("project_add_prompt")),
        );

        let max_items = body_rows.saturating_sub(4).max(1);
        let scroll = if selected >= max_items {
            selected + 1 - max_items
        } else {
            0
        };
        for (offset, (idx, proj)) in self
            .registered_projects
            .iter()
            .enumerate()
            .skip(scroll)
            .take(max_items)
            .enumerate()
        {
            let row = (2 + offset) as u16;
            let is_sel = idx == selected;
            let cur_mark = if proj.active { "*" } else { " " };
            let ptr = if is_sel { "›" } else { " " };
            let line = format!(
                "{ptr}{cur_mark} {:<16} {:>3} open / {:<3} total  {}",
                clip(&proj.name, 16),
                proj.open_count,
                proj.ticket_count,
                proj.root.display()
            );
            push_span(
                spans,
                row,
                pad_clip(&line, body_cols),
                if is_sel {
                    ROLE_SELECTED
                } else if proj.active {
                    ROLE_OK
                } else {
                    ROLE_NORMAL
                },
                Some(HitTarget::SelectProject(idx)),
            );
        }

        if body_rows >= 3 {
            let fy = (body_rows - 1) as u16;
            if let Some((msg, is_err)) = &self.message {
                push_span(
                    spans,
                    fy,
                    clip(msg, body_cols),
                    if *is_err { ROLE_ERR } else { ROLE_OK },
                    None,
                );
            } else {
                push_span(
                    spans,
                    fy,
                    clip(
                        "Tickets remain isolated per project (<store>/tasks/<scope>.sqlite).",
                        body_cols,
                    ),
                    ROLE_KEY,
                    None,
                );
            }
        }
        (0, 0, false)
    }

    pub(super) fn append_ops_leaderboard(
        &self,
        out: &mut Vec<(String, u8, Option<HitTarget>)>,
        width: usize,
    ) {
        out.push((String::new(), ROLE_NORMAL, None));
        out.push((
            "Agent Honor & Persona Leaderboard".into(),
            ROLE_ACCENT,
            None,
        ));
        if self.leaderboard.is_empty() {
            out.push(("No agent personas recorded yet.".into(), ROLE_DIM, None));
            return;
        }
        out.push((
            clip(
                "#   PERSONA            SCORE  TICKETS  RATING  COINS  STATUS",
                width,
            ),
            ROLE_HUNK,
            None,
        ));
        for (i, row) in self.leaderboard.iter().take(20).enumerate() {
            let name = row["display_name"]
                .as_str()
                .or_else(|| row["persona_id"].as_str())
                .unwrap_or("?");
            let coins = row["total_coins"].as_i64().unwrap_or(0);
            let tickets = row["evaluated_tickets"].as_u64().unwrap_or(0);
            let score = row["last_review_score"]
                .as_u64()
                .map(|s| format!("{s}/5"))
                .unwrap_or_else(|| "—".into());
            let rating = if tickets == 0 {
                "—".into()
            } else {
                format!("{:.1}", coins as f64 / tickets as f64)
            };
            let status_str = if let Some(s) = row["status"].as_str() {
                s
            } else if row["status"].get("consolidated_into").is_some() {
                "consolidated"
            } else {
                "eligible"
            };
            let role = match status_str {
                "active" => ROLE_OK,
                "eligible" => ROLE_NORMAL,
                "retired" | "consolidated" => ROLE_WARN,
                _ => ROLE_DIM,
            };
            let line = format!(
                "{:<3} {:<17} {:>5}  {:>7}  {:>6}  {:>5}  {}",
                i + 1,
                clip(name, 17),
                score,
                tickets,
                rating,
                coins,
                status_str
            );
            out.push((clip(&line, width), role, None));
        }
    }
}
