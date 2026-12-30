//! Adaptive terminal renderer for the native floating Todo panel.
use super::{
    EditorMode, HitTarget, TodoFrame, TodoPanel, TodoSpan, ViewTab, ROLE_ACCENT, ROLE_DIM,
    ROLE_ERR, ROLE_KEY, ROLE_NORMAL, ROLE_OK, ROLE_SELECTED, ROLE_TAB_OFF, ROLE_TAB_ON, ROLE_WARN,
};
use unicode_width::UnicodeWidthStr;

impl TodoPanel {
    pub fn render(&mut self, body_rows: usize, body_cols: usize) -> TodoFrame {
        self.last_rows = body_rows.max(1);
        self.last_cols = body_cols.max(1);
        let summary = self.bar_summary();
        let title = format!("Todo · {} [P]", self.project_name);
        let title_right = format!(
            "{} working · {} reviews",
            summary.active_count, summary.attention_count
        );

        let mut spans = Vec::new();
        let mut cursor = (0i16, 0i16, false);

        if self.compact {
            self.render_compact(&mut spans, body_rows, body_cols);
        } else if self.show_help {
            self.render_help(&mut spans, body_rows);
        } else if let Some(prompt) = self.preview_text.clone() {
            push_span(
                &mut spans,
                0,
                "Prompt preview (Esc/Enter to close)",
                ROLE_ACCENT,
                None,
            );
            for (i, line) in prompt.lines().take(body_rows.saturating_sub(2)).enumerate() {
                push_span(
                    &mut spans,
                    (i + 1) as u16,
                    clip(line, body_cols),
                    ROLE_NORMAL,
                    None,
                );
            }
        } else if !matches!(self.editor, EditorMode::None) {
            cursor = self.render_editor(&mut spans, body_rows, body_cols);
        } else {
            self.render_tabs(&mut spans, body_cols, &summary);
            if body_rows > 2 {
                let wide = body_cols >= 74;
                if wide {
                    let list_w = (body_cols / 3).clamp(24, 34);
                    let detail_x = list_w + 1;
                    let detail_w = body_cols.saturating_sub(detail_x);
                    let content_rows = body_rows.saturating_sub(2);
                    let items = self.current_list();
                    let detail_lines = self.build_detail_lines(detail_w);
                    for r in 0..content_rows {
                        let y = (r + 1) as u16;
                        if r < items.len().saturating_sub(self.list_scroll) {
                            let idx = self.list_scroll + r;
                            let item = &items[idx];
                            let id = item["id"].as_i64().unwrap_or(0);
                            let selected = Some(id) == self.selected_id || idx == self.list_sel;
                            let marker = if selected { "› " } else { "  " };
                            let label = if id > 0 {
                                format!("{marker}BM-{id} {}", item["title"].as_str().unwrap_or(""))
                            } else {
                                format!("{marker}{}", item["title"].as_str().unwrap_or(""))
                            };
                            let text = pad_clip(&label, list_w);
                            push_span(
                                &mut spans,
                                y,
                                text,
                                if selected { ROLE_SELECTED } else { ROLE_NORMAL },
                                (id > 0).then_some(HitTarget::Issue(id)),
                            );
                        } else {
                            push_span(&mut spans, y, " ".repeat(list_w), ROLE_NORMAL, None);
                        }
                        push_span(&mut spans, y, "│", ROLE_DIM, None);
                        if let Some((text, role, hit)) = detail_lines.get(self.detail_scroll + r) {
                            push_span(&mut spans, y, clip(text, detail_w), *role, hit.clone());
                        }
                    }
                } else if self.narrow_detail {
                    push_span(&mut spans, 1, "← Back ", ROLE_KEY, Some(HitTarget::Back));
                    let lines = self.build_detail_lines(body_cols);
                    let content_rows = body_rows.saturating_sub(3);
                    for r in 0..content_rows {
                        if let Some((text, role, hit)) = lines.get(self.detail_scroll + r) {
                            push_span(
                                &mut spans,
                                (r + 2) as u16,
                                clip(text, body_cols),
                                *role,
                                hit.clone(),
                            );
                        }
                    }
                } else {
                    let items = self.current_list();
                    let content_rows = body_rows.saturating_sub(2);
                    for r in 0..content_rows {
                        if let Some(item) = items.get(self.list_scroll + r) {
                            let id = item["id"].as_i64().unwrap_or(0);
                            let selected = Some(id) == self.selected_id
                                || self.list_scroll + r == self.list_sel;
                            let marker = if selected { "› " } else { "  " };
                            let label = if id > 0 {
                                format!(
                                    "{marker}BM-{id}  {}  {}",
                                    item["state"].as_str().unwrap_or(""),
                                    item["title"].as_str().unwrap_or("")
                                )
                            } else {
                                format!("{marker}{}", item["title"].as_str().unwrap_or(""))
                            };
                            push_span(
                                &mut spans,
                                (r + 1) as u16,
                                pad_clip(&label, body_cols),
                                if selected { ROLE_SELECTED } else { ROLE_NORMAL },
                                (id > 0).then_some(HitTarget::Issue(id)),
                            );
                        }
                    }
                }
            }
            if body_rows >= 2 {
                self.render_footer(&mut spans, (body_rows - 1) as u16, body_cols);
            }
        }

        self.last_hits = spans.clone();
        TodoFrame {
            title,
            title_right,
            spans,
            cursor_row: cursor.0,
            cursor_col: cursor.1,
            cursor_visible: cursor.2,
        }
    }

    fn render_compact(&self, spans: &mut Vec<TodoSpan>, body_rows: usize, body_cols: usize) {
        let running = self.status["running"].as_array();
        if let Some(first) = running.and_then(|a| a.first()) {
            let line = format!(
                "● {} · {} · attempt #{}",
                first["issue_identifier"].as_str().unwrap_or("BM-?"),
                first["worker_host"].as_str().unwrap_or("local"),
                first["attempt"].as_i64().unwrap_or(1)
            );
            push_span(spans, 0, clip(&line, body_cols), ROLE_OK, None);
        } else {
            push_span(
                spans,
                0,
                clip("○ No active workers · compact pin", body_cols),
                ROLE_DIM,
                None,
            );
        }
        if body_rows > 1 {
            let rev = self.review_items().len();
            let line = format!("Reviews: {rev}   [Ctrl-P Restore]");
            push_span(
                spans,
                1,
                clip(&line, body_cols),
                ROLE_WARN,
                Some(HitTarget::Action("compact")),
            );
        }
    }

    fn render_tabs(
        &self,
        spans: &mut Vec<TodoSpan>,
        body_cols: usize,
        summary: &super::TodoBarSummary,
    ) {
        let proj_badge = if body_cols >= 74 {
            format!("[Project: {} ▾]", clip(&self.project_name, 14))
        } else {
            format!("[{} ▾]", clip(&self.project_name, 10))
        };
        let mut used = 0usize;
        if proj_badge.width() < body_cols {
            let pw = proj_badge.width();
            push_span(
                spans,
                0,
                proj_badge,
                ROLE_ACCENT,
                Some(HitTarget::ProjectSwitcher),
            );
            push_span(spans, 0, " ", ROLE_NORMAL, None);
            used += pw + 1;
        }
        let defs = [
            (ViewTab::Today, " Today ".to_string()),
            (
                ViewTab::Review,
                if summary.attention_count > 0 {
                    format!(" Review {} ", summary.attention_count)
                } else {
                    " Review ".into()
                },
            ),
            (
                ViewTab::Live,
                if summary.active_count > 0 {
                    format!(" Live {} ", summary.active_count)
                } else {
                    " Live ".into()
                },
            ),
            (ViewTab::Issues, " Issues ".into()),
            (ViewTab::History, " History ".into()),
            (ViewTab::Ops, " Ops ".into()),
        ];
        for (tab, label) in defs {
            let w = label.width();
            if used + w > body_cols {
                break;
            }
            let role = if self.tab == tab {
                ROLE_TAB_ON
            } else {
                ROLE_TAB_OFF
            };
            push_span(spans, 0, label, role, Some(HitTarget::Tab(tab)));
            push_span(spans, 0, " ", ROLE_NORMAL, None);
            used += w + 1;
        }
        if self.pending_updates > 0 && used + 14 <= body_cols {
            push_span(
                spans,
                0,
                format!(" {} new ", self.pending_updates),
                ROLE_WARN,
                Some(HitTarget::Action("apply_updates")),
            );
        }
    }

    fn render_footer(&self, spans: &mut Vec<TodoSpan>, y: u16, body_cols: usize) {
        if let Some((msg, is_err)) = &self.message {
            push_span(
                spans,
                y,
                clip(msg, body_cols),
                if *is_err { ROLE_ERR } else { ROLE_OK },
                None,
            );
            return;
        }
        let hint = if body_cols >= 68 {
            "↑↓ Sel  Tab Focus  P Project  / Find  n New  Ctrl-E Expand  ? Help"
        } else {
            "↑↓ Sel  P Project  / Find  n New  ? Help"
        };
        push_span(spans, y, clip(hint, body_cols), ROLE_KEY, None);
    }

    fn render_help(&self, spans: &mut Vec<TodoSpan>, body_rows: usize) {
        let rows = [
            "Backmux Todo Keyboard Shortcuts (Esc or ? to close)",
            "  1-6 / [ ]     Switch view (Today, Review, Live, Issues, History, Ops)",
            "  ↑/↓  PgUp/Dn  Select item or scroll detail",
            "  Tab / Enter   Focus detail / open selected / cycle sub-tabs",
            "  /             Search issues (or search recording in Replay tab)",
            "  n             New issue (checks duplicates as you type)",
            "  a             Approve proposal (rev-checked) or Approve merge",
            "  c / i / R     Request changes / Ask question / Reject proposal",
            "  p             Preview prompt (or Replay @ time in Activity)",
            "  P             Switch project or register a project directory",
            "  Ctrl-E        Expand / restore floating window",
            "  Ctrl-P        Compact pinned-run mode while typing in a pane",
            "  Alt-Arrows    Move window · Alt-Shift-Arrows resize window",
        ];
        for (i, line) in rows.iter().take(body_rows).enumerate() {
            push_span(
                spans,
                i as u16,
                (*line).to_string(),
                if i == 0 { ROLE_ACCENT } else { ROLE_NORMAL },
                None,
            );
        }
    }

    fn render_editor(
        &self,
        spans: &mut Vec<TodoSpan>,
        body_rows: usize,
        body_cols: usize,
    ) -> (i16, i16, bool) {
        match &self.editor {
            EditorMode::Feedback {
                issue_id,
                action,
                revision,
                is_fix,
            } => {
                let hdr = if *is_fix {
                    format!("Feedback for BM-{issue_id} -> Rework (Enter submit, Esc cancel)")
                } else {
                    format!("Reason for '{action}' on BM-{issue_id} rev {revision} (Enter submit, Esc cancel)")
                };
                push_span(spans, 0, clip(&hdr, body_cols), ROLE_ACCENT, None);
                let val = self
                    .drafts
                    .get(&Self::draft_key(*issue_id, action))
                    .map(String::as_str)
                    .unwrap_or("");
                push_span(
                    spans,
                    2,
                    clip(&format!("> {val}"), body_cols),
                    ROLE_NORMAL,
                    None,
                );
                if let Some((msg, is_err)) = &self.message {
                    push_span(
                        spans,
                        4,
                        clip(msg, body_cols),
                        if *is_err { ROLE_ERR } else { ROLE_OK },
                        None,
                    );
                }
                (
                    2,
                    (2 + val.width()).min(body_cols.saturating_sub(1)) as i16,
                    true,
                )
            }
            EditorMode::NewIssue { field } => {
                push_span(
                    spans,
                    0,
                    "Report Defect / New Ticket (Tab next field, Enter submit, Esc cancel)",
                    ROLE_ACCENT,
                    None,
                );
                let prio = ["normal", "high", "critical", "low"][self.new_priority % 4];
                let dest = if self.new_dest_backlog {
                    "Backlog (capture only)"
                } else {
                    "Todo (queue for work)"
                };
                let lines = [
                    format!("Title:     {}", self.new_title),
                    format!("Evidence:  {}", self.new_note),
                    format!("BlockedBy: {}", self.new_blocked_by),
                    format!("Priority:  [{prio}] (Space cycle)"),
                    format!("Target:    [{dest}] (Space toggle)"),
                ];
                for (i, line) in lines.iter().enumerate() {
                    push_span(
                        spans,
                        (i + 1) as u16,
                        clip(line, body_cols),
                        if *field == i {
                            ROLE_SELECTED
                        } else {
                            ROLE_NORMAL
                        },
                        None,
                    );
                }
                if !self.new_dups.is_empty() && body_rows > 8 {
                    push_span(spans, 7, "Possible duplicates:", ROLE_WARN, None);
                    for (i, d) in self
                        .new_dups
                        .iter()
                        .take(body_rows.saturating_sub(9))
                        .enumerate()
                    {
                        push_span(
                            spans,
                            (8 + i) as u16,
                            clip(
                                &format!("  BM-{} {}", d["id"], d["title"].as_str().unwrap_or("")),
                                body_cols,
                            ),
                            ROLE_DIM,
                            None,
                        );
                    }
                }
                let cy = (1 + *field) as i16;
                (cy, 11, *field < 3)
            }
            EditorMode::Search => {
                push_span(
                    spans,
                    0,
                    "Search issues (Enter apply, Esc cancel)",
                    ROLE_ACCENT,
                    None,
                );
                push_span(
                    spans,
                    2,
                    clip(&format!("/ {}", self.filter_query), body_cols),
                    ROLE_NORMAL,
                    None,
                );
                (
                    2,
                    (2 + self.filter_query.width()).min(body_cols.saturating_sub(1)) as i16,
                    true,
                )
            }
            EditorMode::ReplaySearch { target } => {
                push_span(
                    spans,
                    0,
                    clip(
                        &format!("Search recording {target} (Enter find, Esc cancel)"),
                        body_cols,
                    ),
                    ROLE_ACCENT,
                    None,
                );
                push_span(
                    spans,
                    2,
                    clip(&format!("/ {}", self.replay_query), body_cols),
                    ROLE_NORMAL,
                    None,
                );
                (
                    2,
                    (2 + self.replay_query.width()).min(body_cols.saturating_sub(1)) as i16,
                    true,
                )
            }
            EditorMode::ProjectSwitcher { .. } => {
                self.render_project_switcher(spans, body_rows, body_cols)
            }
            EditorMode::None => (0, 0, false),
        }
    }
}

pub(super) fn push_span(
    spans: &mut Vec<TodoSpan>,
    row: u16,
    text: impl Into<String>,
    role: u8,
    hit: Option<HitTarget>,
) {
    spans.push(TodoSpan {
        text: text.into(),
        role,
        row,
        hit,
    });
}

pub(super) fn clip(s: &str, max_cols: usize) -> String {
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if w + cw > max_cols {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}

pub(super) fn pad_clip(s: &str, cols: usize) -> String {
    let c = clip(s, cols);
    let w = c.width();
    if w < cols {
        format!("{c}{}", " ".repeat(cols - w))
    } else {
        c
    }
}
