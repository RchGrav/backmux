//! Keyboard and mouse input handling for the floating ACP changes window.

use std::path::Path;

use super::ui::{ChangesInbox, FileMode, InboxAction, InboxView};

impl ChangesInbox {
    pub fn list_len(&self) -> usize {
        match &self.view {
            InboxView::Agents => self.agents.len(),
            InboxView::Files { .. } => self.current_agent().map_or(0, |a| a.files.len()),
            InboxView::File { mode, .. } => {
                if let Some(rows) = self.cached_visible_file_rows() {
                    rows.len()
                } else {
                    self.current_file()
                        .map_or(0, |(_, f)| self.compute_visible_file_rows(f, *mode).len())
                }
            }
        }
    }

    pub fn clamp_selection(&mut self, viewport_rows: usize) {
        self.ensure_visible_file_rows();
        let len = self.list_len();
        if len == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        if self.selected >= len {
            self.selected = len - 1;
        }
        let vp = viewport_rows.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + vp {
            self.scroll = self.selected + 1 - vp;
        }
        let max_scroll = len.saturating_sub(vp);
        if self.scroll > max_scroll {
            self.scroll = max_scroll;
        }
    }

    pub(super) fn viewport_rows(body_rows: usize, view: &InboxView, filter_shown: bool) -> usize {
        let chrome = match view {
            InboxView::Agents => 2,
            InboxView::Files { .. } => 5,
            InboxView::File { .. } => 5 + usize::from(filter_shown),
        };
        body_rows.saturating_sub(chrome).max(1)
    }

    pub fn handle_key(
        &mut self,
        key: &[u8],
        body_rows: usize,
        home: Option<&Path>,
    ) -> InboxAction {
        if !self.is_open() || key.is_empty() {
            return InboxAction::None;
        }
        self.ensure_visible_file_rows();
        let filter_shown =
            self.filter_editing || !self.filter_query.is_empty() || !self.exclusions.is_empty();
        let vp = Self::viewport_rows(body_rows, &self.view, filter_shown);

        if self.filter_editing {
            return self.handle_filter_key(key, vp);
        }

        if key == b"v" && self.current_file().is_some() {
            self.path_page = self.path_page.wrapping_add(1);
            return InboxAction::Redraw;
        }
        if matches!(self.view, InboxView::Files { .. }) {
            self.path_page = 0;
        }

        // Escape closes the floating window (or clears active filter first if set? Esc closes window cleanly; 'c' clears exclusions).
        if key == b"\x1b" {
            self.close();
            return InboxAction::Close;
        }

        let is_up = key == b"k" || key == b"\x1b[A" || key == b"\x1bOA";
        let is_down = key == b"j" || key == b"\x1b[B" || key == b"\x1bOB";
        let is_pgup = key == b"\x1b[5~" || key == b"\x15";
        let is_pgdn = key == b"\x1b[6~" || key == b"\x04";
        let is_back = key == b"\x7f" || key == b"\x08" || key == b"\x1b[D" || key == b"\x1bOD";
        let is_enter = key == b"\r" || key == b"\n";

        if is_up {
            self.selected = self.selected.saturating_sub(1);
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }
        if is_down {
            let len = self.list_len();
            if self.selected + 1 < len {
                self.selected += 1;
            }
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }
        if is_pgup {
            self.selected = self.selected.saturating_sub(vp);
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }
        if is_pgdn {
            let len = self.list_len();
            if len > 0 {
                self.selected = (self.selected + vp).min(len - 1);
            }
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }
        if key == b"g" {
            self.selected = 0;
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }
        if key == b"G" {
            let len = self.list_len();
            if len > 0 {
                self.selected = len - 1;
            }
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }

        match self.view.clone() {
            InboxView::Agents => {
                if is_enter {
                    if let Some(ag) = self.agents.get(self.selected) {
                        let bid = ag.broker_id.clone();
                        self.view = InboxView::Files { broker_id: bid };
                        self.selected = 0;
                        self.scroll = 0;
                        self.mark_current_agent_seen();
                    }
                    return InboxAction::Redraw;
                }
            }
            InboxView::Files { broker_id } => {
                if is_back {
                    let idx = self
                        .agents
                        .iter()
                        .position(|a| a.broker_id == broker_id)
                        .unwrap_or(0);
                    self.view = InboxView::Agents;
                    self.selected = idx;
                    self.scroll = 0;
                    return InboxAction::Redraw;
                }
                if key == b"e" {
                    return self.launch_editor_for_current(home);
                }
                if is_enter {
                    if let Some(ag) = self.agents.iter().find(|a| a.broker_id == broker_id) {
                        if let Some(f) = ag.files.get(self.selected) {
                            let path = f.display_path.clone();
                            self.view = InboxView::File {
                                broker_id,
                                path,
                                mode: FileMode::Diff,
                            };
                            self.selected = 0;
                            self.scroll = 0;
                            self.filter_query.clear();
                            self.clear_exclusions();
                        }
                    }
                    return InboxAction::Redraw;
                }
            }
            InboxView::File {
                broker_id,
                path,
                mode,
            } => {
                if is_back {
                    let idx = self
                        .agents
                        .iter()
                        .find(|a| a.broker_id == broker_id)
                        .and_then(|a| a.files.iter().position(|f| f.display_path == path))
                        .unwrap_or(0);
                    self.view = InboxView::Files { broker_id };
                    self.selected = idx;
                    self.scroll = 0;
                    return InboxAction::Redraw;
                }
                match key {
                    b"d" => self.set_file_mode(FileMode::Diff, vp),
                    b"b" => self.set_file_mode(FileMode::Before, vp),
                    b"a" => self.set_file_mode(FileMode::After, vp),
                    b"/" => {
                        self.filter_editing = true;
                    }
                    b" " => {
                        self.toggle_similar_on_selected();
                        self.clamp_selection(vp);
                    }
                    b"c" => {
                        self.filter_query.clear();
                        self.clear_exclusions();
                        self.clamp_selection(vp);
                    }
                    b"n" | b"p" if mode == FileMode::Diff => {
                        self.jump_hunk(key == b"n", vp);
                    }
                    b"e" => return self.launch_editor_for_current(home),
                    _ => return InboxAction::Redraw,
                }
                return InboxAction::Redraw;
            }
        }
        InboxAction::Redraw
    }

    fn handle_filter_key(&mut self, key: &[u8], vp: usize) -> InboxAction {
        match key {
            b"\x1b" => {
                self.filter_editing = false;
                self.filter_query.clear();
                self.invalidate_visible_rows();
                self.selected = 0;
                self.scroll = 0;
            }
            b"\r" | b"\n" => {
                self.filter_editing = false;
                self.clamp_selection(vp);
            }
            b"\x7f" | b"\x08" => {
                self.filter_query.pop();
                self.invalidate_visible_rows();
                self.selected = 0;
                self.scroll = 0;
            }
            _ => {
                if let Ok(s) = std::str::from_utf8(key) {
                    for ch in s.chars() {
                        if !ch.is_control() && self.filter_query.len() < 80 {
                            self.filter_query.push(ch);
                        }
                    }
                    self.invalidate_visible_rows();
                    self.selected = 0;
                    self.scroll = 0;
                }
            }
        }
        InboxAction::Redraw
    }

    pub(super) fn set_file_mode(&mut self, next: FileMode, vp: usize) {
        if let InboxView::File { mode, .. } = &mut self.view {
            if *mode != next {
                *mode = next;
                self.invalidate_visible_rows();
                self.selected = 0;
                self.scroll = 0;
                self.clamp_selection(vp);
            }
        }
    }

    fn jump_hunk(&mut self, forward: bool, vp: usize) {
        if !matches!(self.view, InboxView::File { .. }) {
            return;
        }
        self.ensure_visible_file_rows();
        let Some(rows) = self.cached_visible_file_rows() else {
            return;
        };
        if forward {
            if let Some(pos) = rows
                .iter()
                .enumerate()
                .skip(self.selected + 1)
                .find(|(_, r)| r.is_hunk)
                .map(|(i, _)| i)
            {
                self.selected = pos;
            }
        } else if let Some(pos) = rows
            .iter()
            .enumerate()
            .take(self.selected)
            .rev()
            .find(|(_, r)| r.is_hunk)
            .map(|(i, _)| i)
        {
            self.selected = pos;
        }
        self.clamp_selection(vp);
    }

    pub fn handle_mouse(
        &mut self,
        b: i32,
        body_row: usize,
        body_col: usize,
        release: bool,
        body_rows: usize,
        home: Option<&Path>,
    ) -> InboxAction {
        if !self.is_open() {
            return InboxAction::None;
        }
        self.ensure_visible_file_rows();
        let wheel = (b & 64) != 0;
        let motion = (b & 32) != 0;
        let filter_shown =
            self.filter_editing || !self.filter_query.is_empty() || !self.exclusions.is_empty();
        let vp = Self::viewport_rows(body_rows, &self.view, filter_shown);

        if wheel || (!motion && !release) {
            self.path_page = 0;
        }
        if wheel {
            let down = (b & 1) != 0;
            if down {
                let len = self.list_len();
                if len > 0 {
                    self.selected = (self.selected + 3).min(len - 1);
                }
            } else {
                self.selected = self.selected.saturating_sub(3);
            }
            self.clamp_selection(vp);
            return InboxAction::Redraw;
        }
        if motion || release || (b & 3) != 0 {
            return InboxAction::None;
        }

        // Left-click inside body.
        match self.view.clone() {
            InboxView::Agents => {
                if body_row >= 1 && body_row < body_rows.saturating_sub(1) {
                    let idx = self.scroll + (body_row - 1);
                    if idx < self.agents.len() {
                        self.selected = idx;
                        return self.handle_key(b"\r", body_rows, home);
                    }
                }
            }
            InboxView::Files { .. } => {
                if body_row == 0 && body_col <= 12 {
                    return self.handle_key(b"\x7f", body_rows, home);
                }
                if body_row >= 2 && body_row < body_rows.saturating_sub(3) {
                    let idx = self.scroll + (body_row - 2);
                    if idx < self.list_len() {
                        self.selected = idx;
                        return self.handle_key(b"\r", body_rows, home);
                    }
                }
            }
            InboxView::File { .. } => {
                if body_row == 0 {
                    // Toolbar: " ‹ Files │ [d Diff] [b Before] [a After] [/ Filter] [e Edit] "
                    if body_col < 10 {
                        return self.handle_key(b"\x7f", body_rows, home);
                    } else if body_col < 20 {
                        self.set_file_mode(FileMode::Diff, vp);
                    } else if body_col < 31 {
                        self.set_file_mode(FileMode::Before, vp);
                    } else if body_col < 41 {
                        self.set_file_mode(FileMode::After, vp);
                    } else if body_col < 52 {
                        self.filter_editing = !self.filter_editing;
                    } else if body_col < 63 {
                        return self.launch_editor_for_current(home);
                    }
                    return InboxAction::Redraw;
                }
                let list_top = 4 + usize::from(filter_shown);
                if body_row >= list_top && body_row < body_rows.saturating_sub(1) {
                    let idx = self.scroll + (body_row - list_top);
                    if idx < self.list_len() {
                        self.selected = idx;
                        self.clamp_selection(vp);
                    }
                }
            }
        }
        InboxAction::Redraw
    }
}
