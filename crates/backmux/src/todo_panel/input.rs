//! Keyboard input and bracketed paste routing for the native floating Todo panel.
use super::{DetailSubTab, EditorMode, FocusPane, TodoAction, TodoGeomOp, TodoPanel, ViewTab};

impl TodoPanel {
    pub fn handle_key(
        &mut self,
        key: &[u8],
        body_rows: usize,
        body_cols: usize,
        _home: Option<&std::path::Path>,
    ) -> TodoAction {
        self.last_rows = body_rows;
        self.last_cols = body_cols;

        // Bracketed paste state machine (handles both split tokens and inline slices).
        if key == b"\x1b[200~" {
            self.pasting = true;
            return TodoAction::None;
        }
        if key == b"\x1b[201~" {
            self.pasting = false;
            return TodoAction::Redraw;
        }
        if key.starts_with(b"\x1b[200~") && key.ends_with(b"\x1b[201~") && key.len() >= 12 {
            let inner = &key[6..key.len() - 6];
            if !matches!(self.editor, EditorMode::None) {
                if let Ok(text) = std::str::from_utf8(inner) {
                    self.insert_pasted_text(text);
                }
            }
            return TodoAction::Redraw;
        }
        if self.pasting {
            if !matches!(self.editor, EditorMode::None) {
                if let Ok(text) = std::str::from_utf8(key) {
                    self.insert_pasted_text(text);
                }
            }
            // Drop pasted bytes when no editor is focused so paste never triggers actions.
            return TodoAction::None;
        }

        // Global window geometry shortcuts.
        match key {
            b"\x05" => return TodoAction::Geom(TodoGeomOp::ExpandToggle),  // Ctrl-E
            b"\x10" => return TodoAction::Geom(TodoGeomOp::CompactToggle), // Ctrl-P
            b"\x1b[1;3A" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 0, dy: -1, dw: 0, dh: 0 }),
            b"\x1b[1;3B" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 0, dy: 1, dw: 0, dh: 0 }),
            b"\x1b[1;3D" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: -2, dy: 0, dw: 0, dh: 0 }),
            b"\x1b[1;3C" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 2, dy: 0, dw: 0, dh: 0 }),
            b"\x1b[1;4A" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 0, dy: 0, dw: 0, dh: -1 }),
            b"\x1b[1;4B" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 0, dy: 0, dw: 0, dh: 1 }),
            b"\x1b[1;4D" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 0, dy: 0, dw: -2, dh: 0 }),
            b"\x1b[1;4C" => return TodoAction::Geom(TodoGeomOp::Nudge { dx: 0, dy: 0, dw: 2, dh: 0 }),
            _ => {}
        }

        if !matches!(self.editor, EditorMode::None) {
            return self.handle_editor_key(key);
        }

        if self.show_help {
            if matches!(key, b"\x1b" | b"?" | b"q" | b"\r" | b"\n") {
                self.show_help = false;
                return TodoAction::Redraw;
            }
            return TodoAction::None;
        }
        if self.preview_text.is_some() {
            if matches!(key, b"\x1b" | b"q" | b"\r" | b"\n") {
                self.preview_text = None;
                return TodoAction::Redraw;
            }
            return TodoAction::None;
        }

        let wide = body_cols >= 74;
        match key {
            b"?" => {
                self.show_help = true;
                TodoAction::Redraw
            }
            b"q" => TodoAction::Close,
            b"\x1b" => {
                if !wide && self.narrow_detail {
                    self.narrow_detail = false;
                    self.focus = FocusPane::List;
                    TodoAction::Redraw
                } else {
                    TodoAction::Close
                }
            }
            b"\t" => {
                if wide {
                    self.focus = if self.focus == FocusPane::List {
                        FocusPane::Detail
                    } else {
                        FocusPane::List
                    };
                } else if self.narrow_detail {
                    self.detail_tab = self.detail_tab.next();
                } else {
                    self.tab = self.tab.next();
                    self.list_sel = 0;
                    self.list_scroll = 0;
                    self.refresh();
                }
                TodoAction::Redraw
            }
            b"\x1b[Z" => {
                self.tab = self.tab.prev();
                self.list_sel = 0;
                self.list_scroll = 0;
                self.refresh();
                TodoAction::Redraw
            }
            b"[" => {
                self.tab = self.tab.prev();
                self.list_sel = 0;
                self.list_scroll = 0;
                self.refresh();
                TodoAction::Redraw
            }
            b"]" => {
                self.tab = self.tab.next();
                self.list_sel = 0;
                self.list_scroll = 0;
                self.refresh();
                TodoAction::Redraw
            }
            b"1" => self.switch_tab(ViewTab::Today),
            b"2" => self.switch_tab(ViewTab::Review),
            b"3" => self.switch_tab(ViewTab::Live),
            b"4" => self.switch_tab(ViewTab::Issues),
            b"5" => self.switch_tab(ViewTab::History),
            b"6" => self.switch_tab(ViewTab::Ops),
            b"/" => {
                if self.detail_tab == DetailSubTab::Replay && self.focus == FocusPane::Detail {
                    let target = self
                        .selected_id
                        .and_then(|id| self.runs_cache.get(&id))
                        .and_then(|rs| rs.last())
                        .and_then(|r| r["execution"].as_str())
                        .and_then(|e| e.split(':').next())
                        .unwrap_or_default()
                        .to_string();
                    self.editor = EditorMode::ReplaySearch { target };
                } else {
                    self.editor = EditorMode::Search;
                }
                TodoAction::Redraw
            }
            b"n" => self.trigger_action("new"),
            b"m" => self.trigger_action("mark_seen"),
            b"p" => {
                if self.detail_tab == DetailSubTab::Activity {
                    let latest = self
                        .selected_id
                        .and_then(|id| self.runs_cache.get(&id))
                        .and_then(|rs| rs.last())
                        .cloned();
                    if let Some(r) = latest {
                        self.open_replay_at(
                            None,
                            r["run"].as_i64(),
                            r["finished_ms"].as_i64().or_else(|| r["started_ms"].as_i64()),
                        )
                    } else {
                        self.open_replay_at(None, None, None)
                    }
                } else {
                    self.trigger_action("preview")
                }
            }
            b"P" => {
                let latest = self
                    .selected_id
                    .and_then(|id| self.runs_cache.get(&id))
                    .and_then(|rs| rs.last())
                    .cloned();
                if let Some(r) = latest {
                    self.open_replay_at(
                        None,
                        r["run"].as_i64(),
                        r["finished_ms"].as_i64().or_else(|| r["started_ms"].as_i64()),
                    )
                } else {
                    self.open_replay_at(None, None, None)
                }
            }
            b"i" => {
                if self
                    .selected_id
                    .is_some_and(|id| self.selected_state(id) == "proposed")
                {
                    self.trigger_action("needs-info")
                } else {
                    TodoAction::None
                }
            }
            b"R" => {
                if self
                    .selected_id
                    .is_some_and(|id| self.selected_state(id) == "proposed")
                {
                    self.trigger_action("reject")
                } else {
                    TodoAction::None
                }
            }
            b"r" => {
                self.refresh();
                TodoAction::Redraw
            }
            b"a" => self.approve_current_shortcut(),
            b"h" => {
                if self.selected_id.is_some_and(|id| {
                    matches!(
                        self.selected_state(id).as_str(),
                        "Agent Review" | "Supervisor Review"
                    )
                }) {
                    self.trigger_action("human_review")
                } else {
                    TodoAction::None
                }
            }
            b"c" => {
                if let Some(id) = self.selected_id {
                    let state = self.selected_state(id);
                    if matches!(
                        state.as_str(),
                        "Human Review" | "Agent Review" | "Supervisor Review"
                    ) {
                        self.open_feedback(id, "rework", 0, true);
                    } else if state == "proposed" {
                        let rev = self
                            .show_cache
                            .get(&id)
                            .and_then(|s| s["issue"]["revision"].as_i64().or_else(|| s["revision"].as_i64()))
                            .unwrap_or(0);
                        self.open_feedback(id, "revise", rev, false);
                    }
                    TodoAction::Redraw
                } else {
                    TodoAction::None
                }
            }
            b"u" => self.trigger_action("replay_undo"),
            b"W" => TodoAction::OpenWeb,
            b"x" => self.trigger_action("replay_exclude"),
            b"\x1b[A" | b"k" => self.move_selection(-1, body_rows),
            b"\x1b[B" | b"j" => self.move_selection(1, body_rows),
            b"\x1b[5~" => self.move_selection(-8, body_rows),
            b"\x1b[6~" => self.move_selection(8, body_rows),
            b"\r" | b"\n" => {
                if !wide && !self.narrow_detail {
                    self.narrow_detail = true;
                    self.focus = FocusPane::Detail;
                } else if self.focus == FocusPane::List {
                    self.focus = FocusPane::Detail;
                } else {
                    self.detail_tab = self.detail_tab.next();
                }
                if let Some(id) = self.selected_id {
                    self.load_detail(id);
                }
                TodoAction::Redraw
            }
            _ => TodoAction::None,
        }
    }

    fn approve_current_shortcut(&mut self) -> TodoAction {
        let Some(id) = self.selected_id else {
            return TodoAction::None;
        };
        match self.selected_state(id).as_str() {
            "proposed" => self.approve_selected_proposal(),
            "Human Review" | "Agent Review" | "Supervisor Review" => {
                self.approve_selected_merge()
            }
            _ => TodoAction::None,
        }
    }

    fn selected_state(&self, id: i64) -> String {
        self.show_cache
            .get(&id)
            .and_then(|s| s["state"].as_str().or_else(|| s["issue"]["state"].as_str()))
            .or_else(|| {
                self.issues
                    .iter()
                    .find(|i| i["id"].as_i64() == Some(id))
                    .and_then(|i| i["state"].as_str())
            })
            .unwrap_or_default()
            .to_string()
    }

    fn switch_tab(&mut self, tab: ViewTab) -> TodoAction {
        self.tab = tab;
        self.list_sel = 0;
        self.list_scroll = 0;
        self.detail_scroll = 0;
        self.narrow_detail = false;
        self.focus = FocusPane::List;
        self.refresh();
        TodoAction::Redraw
    }

    pub(super) fn move_selection(&mut self, delta: isize, body_rows: usize) -> TodoAction {
        if self.focus == FocusPane::Detail && (self.last_cols >= 74 || self.narrow_detail) {
            if delta < 0 {
                self.detail_scroll = self.detail_scroll.saturating_sub((-delta) as usize);
            } else {
                self.detail_scroll = self.detail_scroll.saturating_add(delta as usize);
            }
            return TodoAction::Redraw;
        }
        let items = self.current_list();
        if items.is_empty() {
            return TodoAction::None;
        }
        let max = items.len() - 1;
        let next = (self.list_sel as isize + delta).clamp(0, max as isize) as usize;
        self.list_sel = next;
        let page = body_rows.saturating_sub(4).max(1);
        if self.list_sel < self.list_scroll {
            self.list_scroll = self.list_sel;
        } else if self.list_sel >= self.list_scroll + page {
            self.list_scroll = self.list_sel + 1 - page;
        }
        if let Some(id) = items[next]["id"].as_i64().filter(|&v| v > 0) {
            self.selected_id = Some(id);
            self.detail_scroll = 0;
            self.load_detail(id);
        }
        TodoAction::Redraw
    }

    fn insert_pasted_text(&mut self, text: &str) {
        let sanitized: String = text
            .chars()
            .map(|c| match c {
                '\r' | '\n' => ' ',
                c if c.is_control() => ' ',
                c => c,
            })
            .collect();
        if sanitized.is_empty() {
            return;
        }
        match self.editor.clone() {
            EditorMode::Feedback { issue_id, action, .. } => {
                self.drafts
                    .entry(Self::draft_key(issue_id, &action))
                    .or_default()
                    .push_str(&sanitized);
            }
            EditorMode::NewIssue { field } => {
                match field {
                    0 => {
                        self.new_title.push_str(&sanitized);
                        self.search_duplicates();
                    }
                    1 => self.new_note.push_str(&sanitized),
                    2 => {
                        let digits: String = sanitized.chars().filter(|c| c.is_ascii_digit()).collect();
                        self.new_blocked_by.push_str(&digits);
                    }
                    _ => {}
                }
            }
            EditorMode::Search => self.filter_query.push_str(&sanitized),
            EditorMode::ReplaySearch { .. } => self.replay_query.push_str(&sanitized),
            EditorMode::None => {}
        }
    }

    fn handle_editor_key(&mut self, key: &[u8]) -> TodoAction {
        match key {
            b"\x1b" => {
                self.editor = EditorMode::None;
                return TodoAction::Redraw;
            }
            b"\r" | b"\n" => {
                return match self.editor.clone() {
                    EditorMode::Feedback { .. } => self.submit_feedback(),
                    EditorMode::NewIssue { field: 0 } => {
                        self.editor = EditorMode::NewIssue { field: 1 };
                        TodoAction::Redraw
                    }
                    EditorMode::NewIssue { .. } => self.submit_new_issue(),
                    EditorMode::Search => {
                        self.editor = EditorMode::None;
                        self.refresh();
                        TodoAction::Redraw
                    }
                    EditorMode::ReplaySearch { .. } => self.run_replay_search(),
                    EditorMode::None => TodoAction::None,
                };
            }
            b"\t" => {
                if let EditorMode::NewIssue { field } = self.editor {
                    self.editor = EditorMode::NewIssue {
                        field: (field + 1) % 5,
                    };
                    return TodoAction::Redraw;
                }
                return TodoAction::None;
            }
            b"\x7f" | b"\x08" => {
                match self.editor.clone() {
                    EditorMode::Feedback { issue_id, action, .. } => {
                        if let Some(s) = self.drafts.get_mut(&Self::draft_key(issue_id, &action)) {
                            s.pop();
                        }
                    }
                    EditorMode::NewIssue { field } => {
                        match field {
                            0 => {
                                self.new_title.pop();
                                self.search_duplicates();
                            }
                            1 => { self.new_note.pop(); }
                            2 => { self.new_blocked_by.pop(); }
                            _ => {}
                        }
                    }
                    EditorMode::Search => {
                        self.filter_query.pop();
                        self.refresh();
                    }
                    EditorMode::ReplaySearch { .. } => {
                        self.replay_query.pop();
                    }
                    EditorMode::None => {}
                }
                return TodoAction::Redraw;
            }
            _ => {}
        }
        if let Ok(text) = std::str::from_utf8(key) {
            if text.chars().all(|c| !c.is_control()) {
                match self.editor.clone() {
                    EditorMode::Feedback { issue_id, action, .. } => {
                        self.drafts
                            .entry(Self::draft_key(issue_id, &action))
                            .or_default()
                            .push_str(text);
                    }
                    EditorMode::NewIssue { field } => match field {
                        0 => {
                            self.new_title.push_str(text);
                            self.search_duplicates();
                        }
                        1 => self.new_note.push_str(text),
                        2 => {
                            let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
                            self.new_blocked_by.push_str(&digits);
                        }
                        3 if text == " " => self.new_priority = (self.new_priority + 1) % 4,
                        4 if text == " " => self.new_dest_backlog = !self.new_dest_backlog,
                        _ => {}
                    },
                    EditorMode::Search => {
                        self.filter_query.push_str(text);
                        self.refresh();
                    }
                    EditorMode::ReplaySearch { .. } => {
                        self.replay_query.push_str(text);
                    }
                    EditorMode::None => {}
                }
                return TodoAction::Redraw;
            }
        }
        TodoAction::None
    }
}
