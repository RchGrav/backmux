//! Hit testing for the floating Agents panel.
use super::{AgentsMode, AgentsPanel, FormFocus, InboxAction, PanelTab, Path};
use crate::changes_inbox::{CellRole, InboxSpan};
use unicode_width::UnicodeWidthStr;

fn hit(row: &[InboxSpan], col: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (index, span) in row.iter().enumerate() {
        let end = start + span.text.width();
        if col < end {
            return Some((index, col - start));
        }
        start = end;
    }
    None
}

fn footer_key(row: &[InboxSpan], col: usize) -> Option<&[u8]> {
    let (index, offset) = hit(row, col)?;
    let span = &row[index];
    let key = if span.role == CellRole::FooterKey {
        span
    } else {
        let prev = row.get(index.checked_sub(1)?)?;
        if prev.role != CellRole::FooterKey {
            return None;
        }
        prev
    };
    let text = key.text.as_str();
    match text {
        "Enter" => Some(b"\r"),
        "Esc" => Some(b"\x1b"),
        "Tab" => Some(b"\t"),
        "↑↓" | "↑↓/PgUp/PgDn" => Some(
            if index > 0 && offset == 0 && span.role == CellRole::FooterKey {
                b"\x1b[A"
            } else {
                b"\x1b[B"
            },
        ),
        "←→" => Some(if offset == 0 && span.role == CellRole::FooterKey {
            b"\x1b[D"
        } else {
            b"\x1b[C"
        }),
        "PgUp/PgDn" => Some(if offset < 4 && span.role == CellRole::FooterKey {
            b"\x1b[5~"
        } else {
            b"\x1b[6~"
        }),
        _ if text.len() == 1 => Some(text.as_bytes()),
        _ => None,
    }
}

// The selected row anchors the visible slice, including filtered pickers and notices.
fn index_at(rows: &[Vec<InboxSpan>], row: usize, selected: usize) -> Option<usize> {
    let span = rows.get(row)?.first()?;
    if !matches!(span.role, CellRole::Normal | CellRole::Selected) || span.text.is_empty() {
        return None;
    }
    let anchor = rows
        .iter()
        .position(|line| line.first().is_some_and(|s| s.role == CellRole::Selected))?;
    (selected + row).checked_sub(anchor)
}

impl AgentsPanel {
    pub fn handle_mouse(
        &mut self,
        button: i32,
        row: usize,
        col: usize,
        release: bool,
        height: usize,
        home: Option<&Path>,
    ) -> InboxAction {
        if !self.open || row >= height {
            return InboxAction::None;
        }
        if row == 0 && !release && button == 0 {
            let tabs = self.tab_header(self.last_render_cols.unwrap_or(80));
            if let Some((i, _)) = hit(&tabs, col) {
                if tabs[i].role == CellRole::TabIdle {
                    let label = tabs[i].text.as_str();
                    if label.contains("Changes") {
                        self.switch_tab(PanelTab::Changes);
                    } else if label.contains("Leaderboard") || label.contains("Rank") {
                        if self.tab != PanelTab::Agents {
                            self.switch_tab(PanelTab::Agents);
                        }
                        self.view = super::super::AgentsView::Leaderboard;
                        self.selected = 0;
                        self.refresh_matrix();
                    } else {
                        self.view = super::super::AgentsView::Profiles;
                        self.switch_tab(PanelTab::Agents);
                    }
                    return InboxAction::Redraw;
                }
            }
            return InboxAction::None;
        }
        if self.tab == PanelTab::Changes {
            return self.changes.handle_mouse(
                button,
                row.saturating_sub(1),
                col,
                release,
                height.saturating_sub(1).max(1),
                home,
            );
        }
        if release || row == 0 {
            return InboxAction::None;
        }
        if matches!(button, 64 | 65) {
            if matches!(&self.mode, AgentsMode::Rename { .. })
                || matches!(&self.mode, AgentsMode::Form(f) if matches!(f.focus, FormFocus::EditingName | FormFocus::EnteringKey { .. } | FormFocus::PickModel { custom: true, .. }))
            {
                return InboxAction::None;
            }
            return self.handle_key(
                if button == 64 { b"\x1b[A" } else { b"\x1b[B" },
                height,
                home,
            );
        }
        if button != 0 {
            return InboxAction::None;
        }

        // Compact forms move both the footer keys and the launch button.
        let Some(cols) = self.last_render_cols.filter(|&width| col < width) else {
            return InboxAction::None;
        };
        let frame = self.render(height, cols);
        let Some(line) = frame.rows.get(row) else {
            return InboxAction::None;
        };
        if let Some(key) = footer_key(line, col) {
            return self.handle_key(key, height, home);
        }
        let total = self.list_len();
        match &mut self.mode {
            AgentsMode::List => {
                if total == 0 {
                    if line
                        .first()
                        .is_some_and(|s| s.text.trim_start().starts_with("Press n "))
                    {
                        return self.handle_key(b"n", height, home);
                    }
                    return InboxAction::None;
                }
                let Some(index) = index_at(&frame.rows, row, self.selected).filter(|&i| i < total)
                else {
                    return InboxAction::None;
                };
                self.selected = index;
                InboxAction::Redraw
            }
            AgentsMode::Rename { .. } => InboxAction::None,
            AgentsMode::Form(form) => {
                match &mut form.focus {
                    FormFocus::PickHarness { selected, .. }
                    | FormFocus::PickModel {
                        selected,
                        custom: false,
                        ..
                    } => {
                        let Some(index) = index_at(&frame.rows, row, *selected) else {
                            return InboxAction::None;
                        };
                        *selected = index;
                    }
                    FormFocus::PickModel { custom: true, .. } | FormFocus::EnteringKey { .. } => return InboxAction::None,
                    FormFocus::Fields | FormFocus::EditingName => {
                        let Some(field) = row.checked_sub(3).filter(|i| *i < form.field_count())
                        else {
                            return InboxAction::None;
                        };
                        if field + 1 == form.field_count() {
                            let text = &line[0].text;
                            let Some((button, hint)) = text.split_once(']') else {
                                return InboxAction::None;
                            };
                            if button.split_once('[').is_none_or(|(left, _)| col < left.width()) {
                                return InboxAction::None;
                            }
                            if col > button.width() {
                                if col < button.width() + 1 + hint.width()
                                    && hint.contains("Save only")
                                {
                                    form.focus = FormFocus::Fields;
                                    return self.handle_key(b"s", height, home);
                                }
                                return InboxAction::None;
                            }
                        }
                        form.focus = FormFocus::Fields;
                        form.field = field;
                    }
                }
                self.handle_key(b"\r", height, home)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(panel: &mut AgentsPanel, label: &str) -> InboxAction {
        click_at(panel, 80, label, true)
    }

    fn click_at(panel: &mut AgentsPanel, cols: usize, label: &str, last: bool) -> InboxAction {
        let screen = panel.render(18, cols);
        for (row, spans) in screen.rows.iter().enumerate().rev() {
            if !last && row + 1 == screen.rows.len() {
                continue;
            }
            let text = spans.iter().map(|s| s.text.as_str()).collect::<String>();
            if let Some((left, _)) = text.split_once(label) {
                let col = left.width();
                assert!(col < cols);
                let outcome = panel.handle_mouse(0, row, col, false, 18, None);
                let _ = panel.handle_mouse(0, row, col, true, 18, None);
                return outcome;
            }
        }
        panic!("Missing control: {label}");
    }

    #[test]
    fn compact_save_and_cancel_follow_the_displayed_width_after_resize() {
        for cols in [44, 48, 50, 60, 62, 69, 70, 73, 74, 80] {
            let targets: &[bool] = if cols < 50 { &[true] } else { &[true, false] };
            for &footer in targets {
                let dir = tempfile::tempdir().unwrap();
                let mut panel = AgentsPanel::new(dir.path().to_owned());
                panel.toggle(None, true);
                panel.handle_key(b"n", 18, None);
                panel.render(18, 132);
                let action = click_at(&mut panel, cols, "Action:", false);
                assert!(matches!(action, InboxAction::None));
                let action = click_at(&mut panel, cols, "Save only", footer);
                assert!(matches!(action, InboxAction::Redraw), "{cols} footer={footer}");
                assert_eq!(panel.profiles.len(), 1);
                assert!(matches!(panel.mode, AgentsMode::List));
                panel.handle_key(b"n", 18, None);
                click_at(&mut panel, cols, "Cancel", true);
                assert!(matches!(panel.mode, AgentsMode::List));
                assert_eq!(panel.profiles.len(), 1);
            }
        }
    }

    #[test]
    fn pointer_can_create_pick_save_edit_launch_and_switch_tabs() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_owned());
        panel.toggle(None, true);
        click(&mut panel, "New");
        click(&mut panel, "Harness:");
        let AgentsMode::Form(f) = &panel.mode else {
            panic!()
        };
        assert!(matches!(f.focus, FormFocus::PickHarness { .. }));
        panel.handle_mouse(0, 2, 4, false, 18, None);
        click(&mut panel, "Save only");
        assert_eq!(panel.profiles.len(), 1);
        click(&mut panel, "Edit");
        assert!(matches!(panel.mode, AgentsMode::Form(_)));
        click(&mut panel, "Cancel");
        click(&mut panel, "Changes");
        assert_eq!(panel.tab, PanelTab::Changes);
        panel.handle_mouse(0, 0, 3, false, 18, None);
        assert_eq!(panel.tab, PanelTab::Agents);
        let launch = click(&mut panel, "Launch/Open");
        assert!(matches!(launch, InboxAction::OpenEditor(_)));
    }

    #[test]
    fn scrolled_rows_follow_the_visible_selection_and_ignore_blank_space() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = AgentsPanel::new(dir.path().to_owned());
        panel.toggle(None, true);
        panel.handle_key(b"n", 18, None);
        panel.handle_key(b"s", 18, None);
        panel.profiles.resize(25, panel.profiles[0].clone());
        panel.selected = 24;
        let with_notice = panel.render(10, 80);
        assert_eq!(index_at(&with_notice.rows, 2, 24), Some(21));
        panel.notice = None;
        let screen = panel.render(10, 80);
        assert_eq!(index_at(&screen.rows, 2, 24), Some(20));
        assert_eq!(index_at(&screen.rows, 7, 24), None);
        panel.handle_mouse(0, 2, 4, false, 10, None);
        assert_eq!(panel.selected, 20);
        assert!(matches!(
            panel.handle_mouse(0, 9, 6, false, 10, None),
            InboxAction::None
        ));
    }
}
