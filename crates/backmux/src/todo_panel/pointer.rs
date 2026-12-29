//! Mouse pointer and wheel hit-testing for the native floating Todo panel.
use super::{FocusPane, HitTarget, TodoAction, TodoPanel};
use unicode_width::UnicodeWidthStr;

impl TodoPanel {
    pub fn handle_mouse(
        &mut self,
        button: i32,
        row: usize,
        col: usize,
        release: bool,
        body_rows: usize,
        body_cols: usize,
    ) -> TodoAction {
        self.last_rows = body_rows;
        self.last_cols = body_cols;

        // Wheel events (SGR 64 = up, 65 = down).
        if button == 64 {
            return self.move_selection(-2, body_rows);
        }
        if button == 65 {
            return self.move_selection(2, body_rows);
        }
        if release || (button & 32) != 0 || (button & 3) != 0 {
            return TodoAction::None;
        }

        // Re-render current geometry for exact Unicode-width column hit testing.
        let _ = self.render(body_rows, body_cols);
        let mut cursor_col = 0usize;
        let mut cur_row: Option<u16> = None;
        let mut matched: Option<HitTarget> = None;
        for sp in &self.last_hits {
            if cur_row != Some(sp.row) {
                cur_row = Some(sp.row);
                cursor_col = 0;
            }
            let w = sp.text.width();
            if sp.row as usize == row && col >= cursor_col && col < cursor_col + w && sp.hit.is_some() {
                matched = sp.hit.clone();
                break;
            }
            cursor_col += w;
        }

        match matched {
            Some(HitTarget::Tab(tab)) => {
                self.tab = tab;
                self.narrow_detail = false;
                self.focus = FocusPane::List;
                self.sync_selection_for_view();
                TodoAction::Redraw
            }
            Some(HitTarget::DetailTab(dt)) => {
                self.detail_tab = dt;
                self.detail_scroll = 0;
                self.focus = FocusPane::Detail;
                TodoAction::Redraw
            }
            Some(HitTarget::Issue(id)) => {
                self.selected_id = Some(id);
                self.detail_scroll = 0;
                if body_cols < 74 {
                    self.narrow_detail = true;
                    self.focus = FocusPane::Detail;
                }
                self.ensure_detail_loaded(id);
                TodoAction::Redraw
            }
            Some(HitTarget::Back) => {
                self.narrow_detail = false;
                self.focus = FocusPane::List;
                TodoAction::Redraw
            }
            Some(HitTarget::ReplayAt {
                event_seq,
                run,
                time_ms,
            }) => self.open_replay_at(event_seq, run, time_ms),
            Some(HitTarget::ProjectSwitcher) => self.open_project_switcher(),
            Some(HitTarget::SelectProject(idx)) => self.select_project_index(idx),
            Some(HitTarget::Action("project_add_prompt")) => self.start_project_add_prompt(),
            Some(HitTarget::Action(act)) => self.trigger_action(act),
            None => TodoAction::None,
        }
    }
}
