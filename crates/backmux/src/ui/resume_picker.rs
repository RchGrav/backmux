//! Inline `/resume` session picker for `backmux interface`.
//!
//! Lists earlier ACP sessions in the current folder (both running brokers and
//! ended sessions with an event log), newest first. Supports filtering by
//! typing, `Up`/`Down` or `k`/`j` navigation, `Space` turn preview, `Enter` to
//! resume, and `Esc` to leave unchanged.

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::session_mgr::{
    format_relative_time, load_session_preview, now_ms, FolderSession, Preview,
};
use super::wakeup::WakeSender;

use super::{input_wrap::display_width, menu_render::truncate_width as truncate_display};

/// Result of handling a key in `ResumePicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumePickerOutcome {
    Stay,
    Cancel,
    Resume(FolderSession),
    Read { session: String, query: String },
}

/// Interactive `/resume` picker state.
pub struct ResumePicker {
    all: Vec<FolderSession>,
    filtered: Vec<usize>,
    selected: usize,
    filter: String,
    history: Option<String>,
    preview_open: bool,
    pending: Option<Preview>,
    wake: Option<WakeSender>,
    preview_broker_id: Option<String>,
    preview_lines: Vec<String>,
    now: u64,
}

impl ResumePicker {
    pub fn new(sessions: Vec<FolderSession>) -> Self {
        let filtered: Vec<usize> = (0..sessions.len()).collect();
        Self {
            all: sessions,
            filtered,
            selected: 0,
            filter: String::new(),
            history: None,
            preview_open: false,
            pending: None,
            wake: None,
            preview_broker_id: None,
            preview_lines: Vec::new(),
            now: now_ms(),
        }
    }

    pub(super) fn with_history(mut self, query: Option<String>) -> Self {
        self.history = query;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn selected_session(&self) -> Option<&FolderSession> {
        let &idx = self.filtered.get(self.selected)?;
        self.all.get(idx)
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn is_preview_open(&self) -> bool {
        self.preview_open
    }

    fn refilter(&mut self) {
        self.filtered = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, s)| s.matches_filter(&self.filter))
            .map(|(i, _)| i)
            .collect();
        if self.filtered.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len() - 1;
        }
    }

    pub(super) fn with_wake(mut self, wake: Option<WakeSender>) -> Self {
        self.wake = wake;
        self
    }

    pub(super) fn pump(&mut self) -> bool {
        let Some(lines) = self.pending.as_ref().and_then(Preview::take) else {
            return false;
        };
        self.pending = None;
        self.preview_lines = lines;
        true
    }

    fn refresh_preview(&mut self, store: Option<&Path>) {
        if !self.preview_open {
            return;
        }
        let Some(sel) = self.selected_session() else {
            self.preview_broker_id = None;
            self.pending = None;
            self.preview_lines.clear();
            return;
        };
        if self.preview_broker_id.as_deref() == Some(sel.broker_id.as_str()) {
            return;
        }
        let id = sel.broker_id.clone();
        if id.contains(':') {
            self.preview_lines = vec![
                id.clone(),
                sel.display_title(),
                if self.history.is_some() {
                    "Enter reads this source.".into()
                } else {
                    "Enter starts a new agent session with this context.".into()
                },
            ];
            self.pending = None;
            self.preview_broker_id = Some(id);
            return;
        }
        self.pending = None;
        self.preview_lines = match (store, &self.wake) {
            (Some(st), Some(wake)) => match Preview::start(st, &id, wake.clone()) {
                Ok(task) => {
                    self.pending = Some(task);
                    vec!["Reading session…".into()]
                }
                Err(_) => vec!["Cannot start the preview.".into()],
            },
            (Some(st), None) => load_session_preview(st, &id, 6),
            (None, _) => vec!["(Preview unavailable)".to_string()],
        };
        self.preview_broker_id = Some(id);
    }

    /// Processes a key event while the resume picker is open.
    pub fn handle_key(&mut self, key: KeyEvent, store: Option<&Path>) -> ResumePickerOutcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => return ResumePickerOutcome::Cancel,
            KeyCode::Char('c') if ctrl => return ResumePickerOutcome::Cancel,
            KeyCode::Enter => {
                if let Some(sel) = self.selected_session().cloned() {
                    if let Some(query) = &self.history {
                        return ResumePickerOutcome::Read {
                            session: sel.broker_id,
                            query: query.clone(),
                        };
                    }
                    return ResumePickerOutcome::Resume(sel);
                }
                return ResumePickerOutcome::Stay;
            }
            KeyCode::Up => {
                if !self.filtered.is_empty() {
                    self.selected = self.selected.saturating_sub(1);
                    self.refresh_preview(store);
                }
            }
            KeyCode::Down => {
                if self.selected + 1 < self.filtered.len() {
                    self.selected += 1;
                    self.refresh_preview(store);
                }
            }
            KeyCode::Char('k') if !ctrl && !alt && self.filter.is_empty() => {
                if !self.filtered.is_empty() {
                    self.selected = self.selected.saturating_sub(1);
                    self.refresh_preview(store);
                }
            }
            KeyCode::Char('j') if !ctrl && !alt && self.filter.is_empty() => {
                if self.selected + 1 < self.filtered.len() {
                    self.selected += 1;
                    self.refresh_preview(store);
                }
            }
            KeyCode::Char(' ') if !ctrl && !alt && self.filter.is_empty() => {
                self.pending = None;
                self.preview_open = !self.preview_open;
                if self.preview_open {
                    self.preview_broker_id = None;
                    self.refresh_preview(store);
                }
            }
            KeyCode::Tab => {
                self.pending = None;
                self.preview_open = !self.preview_open;
                if self.preview_open {
                    self.preview_broker_id = None;
                    self.refresh_preview(store);
                }
            }
            KeyCode::Backspace => {
                if self.filter.pop().is_some() {
                    self.refilter();
                    self.refresh_preview(store);
                }
            }
            KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => {
                self.filter.push(c);
                self.refilter();
                self.refresh_preview(store);
            }
            _ => {}
        }
        ResumePickerOutcome::Stay
    }

    pub(super) fn panel(&self, width: u16) -> super::selection::Selection {
        let limit = if self.preview_open { 5 } else { 8 };
        let rows = self.filtered.len().min(limit);
        super::selection::Selection::single_rows(
            self.render_lines(width),
            1..1 + rows,
            self.selected.min(limit - 1),
            1,
        )
    }

    /// Renders the picker as inline popup lines for `width`.
    pub fn render_lines(&self, width: u16) -> Vec<Line<'static>> {
        let w = usize::from(width);
        let mut lines = Vec::new();
        let total = self.filtered.len();
        let pos_badge = if total == 0 {
            String::new()
        } else {
            format!(" · {}/{total}", (self.selected + 1).min(total))
        };
        let label = if self.history.is_some() {
            "Project history"
        } else {
            "Resume session"
        };
        let title_head = if self.filter.is_empty() {
            format!("{label}{pos_badge}")
        } else {
            format!("{label}{pos_badge} · filter: {}", self.filter)
        };
        lines.push(Line::from(Span::styled(
            truncate_display(&title_head, w),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));

        if self.filtered.is_empty() {
            lines.push(Line::from(Span::styled(
                truncate_display("No matching sessions.", w),
                Style::default().fg(Color::DarkGray),
            )));
            let hint = if w >= 33 {
                "Backspace Edit filter · Esc Close"
            } else if w >= 26 {
                "Backspace Edit · Esc Close"
            } else {
                "Esc Close"
            };
            lines.push(super::format_ui::styled_key_hints(hint, " · "));
            return lines;
        }

        let max_visible = if self.preview_open { 5 } else { 8 };
        let start = if self.selected >= max_visible {
            self.selected + 1 - max_visible
        } else {
            0
        };
        let end = (start + max_visible).min(self.filtered.len());
        let harness_col = self.filtered[start..end]
            .iter()
            .map(|&idx| display_width(crate::acp::harnesses::harness_label(&self.all[idx].harness)))
            .max()
            .unwrap_or(6)
            .clamp(6, 16);
        let show_age = w >= 36 + harness_col;
        let show_harness = w >= 24 + harness_col;
        let show_state = w >= 17;
        let reserved = 2
            + if show_state { 10 } else { 0 }
            + if show_harness { harness_col + 3 } else { 0 }
            + if show_age { 11 } else { 0 };
        let title_col = w.saturating_sub(reserved).min(64);

        for (pos, &idx) in self.filtered[start..end].iter().enumerate() {
            let row_idx = start + pos;
            let s = &self.all[idx];
            let is_sel = row_idx == self.selected;
            let marker = if is_sel { "▸ " } else { "  " };
            let status = if self.history.is_some() {
                if s.broker_id.starts_with("terminal:") {
                    "recorded"
                } else {
                    "messages"
                }
            } else if s.broker_id.contains(':') {
                "continue"
            } else if s.running {
                "running"
            } else {
                "ended"
            };
            let age = truncate_display(&format_relative_time(s.last_ts_ms, self.now), 8);
            let title = truncate_display(&s.display_title(), title_col);
            let title_pad = " ".repeat(title_col.saturating_sub(display_width(&title)));
            let harness = truncate_display(
                &super::session_mgr::sanitize_session_name(crate::acp::harnesses::harness_label(&s.harness)),
                harness_col,
            );
            let harness_pad = " ".repeat(harness_col.saturating_sub(display_width(&harness)));

            let title_style = if is_sel {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let status_color = if s.running {
                Color::Green
            } else if s.broker_id.contains(':') {
                Color::Yellow
            } else {
                Color::DarkGray
            };
            let mut row = Line::from(vec![
                Span::styled(
                    marker,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{title}{title_pad}"), title_style),
            ]);
            if show_state {
                row.push_span("  ");
            }
            if show_harness {
                row.push_span(Span::styled(
                    format!("{harness}{harness_pad} · "),
                    Style::default().fg(Color::Gray),
                ));
            }
            if show_state {
                row.push_span(Span::styled(
                    format!("{status:<8}"),
                    Style::default().fg(status_color),
                ));
            }
            if show_age {
                row.push_span(Span::styled(
                    format!(" · {age}"),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            lines.push(row);
        }

        if self.preview_open {
            lines.push(Line::from(Span::styled(
                "─ Preview ─",
                Style::default().fg(Color::DarkGray),
            )));
            for pline in &self.preview_lines {
                let text = truncate_display(&format!("  {pline}"), w);
                let style = Style::default().fg(Color::Gray);
                if pline.starts_with("  ") {
                    lines.push(Line::from(super::markdown::render_inline(&text, style)));
                } else {
                    lines.push(Line::from(Span::styled(text, style)));
                }
            }
        }
        let hint_text = if w < 18 {
            "Esc Close"
        } else if self.history.is_some() && w >= 45 {
            "Tab Preview · Type Filter · Enter Read · Esc"
        } else if self.history.is_some() {
            "Enter Read · Esc"
        } else if w < 24 {
            "Enter Open · Esc"
        } else if w < 38 {
            "Enter Resume · Esc Close"
        } else if w < 62 {
            "Enter Resume · Tab Preview · Esc Close"
        } else if self.filter.is_empty() && w < 72 {
            "Enter Resume · Space Preview · Type Filter · Esc Close"
        } else if self.filter.is_empty() {
            "Up/Down Select · Space Preview · Type Filter · Enter Resume · Esc Close"
        } else {
            "Backspace Edit filter · Tab Preview · Enter Resume · Esc Close"
        };
        lines.push(super::format_ui::styled_key_hints(hint_text, " · "));
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, name: Option<&str>, prompt: Option<&str>, running: bool) -> FolderSession {
        FolderSession {
            broker_id: id.into(),
            record_name: None,
            explicit_name: name.map(str::to_string),
            harness: "claude".into(),
            host: None,
            cwd: "/work".into(),
            running,
            first_prompt: prompt.map(str::to_string),
            last_ts_ms: 1_700_000_000_000,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn picker_navigates_with_jk_filters_and_resumes() {
        let mut p = ResumePicker::new(vec![
            sample("a111", Some("auth-fix"), Some("fix login"), true),
            sample("b222", None, Some("refactor parser"), false),
        ]);
        assert_eq!(p.selected_session().unwrap().broker_id, "a111");
        assert_eq!(
            p.handle_key(key(KeyCode::Char('j')), None),
            ResumePickerOutcome::Stay
        );
        assert_eq!(p.selected_session().unwrap().broker_id, "b222");
        assert_eq!(
            p.handle_key(key(KeyCode::Char('k')), None),
            ResumePickerOutcome::Stay
        );
        assert_eq!(p.selected_session().unwrap().broker_id, "a111");

        // Space toggles preview when filter is empty.
        assert!(!p.is_preview_open());
        p.handle_key(key(KeyCode::Char(' ')), None);
        assert!(p.is_preview_open());

        // Typing filters to matching session.
        p.handle_key(key(KeyCode::Char('p')), None);
        p.handle_key(key(KeyCode::Char('a')), None);
        p.handle_key(key(KeyCode::Char('r')), None);
        assert_eq!(p.selected_session().unwrap().broker_id, "b222");

        let out = p.handle_key(key(KeyCode::Enter), None);
        assert!(matches!(out, ResumePickerOutcome::Resume(s) if s.broker_id == "b222"));
    }

    #[test]
    fn narrow_rows_preserve_session_state_and_fit_wide_characters() {
        let mut session = sample("a111", None, Some("テストテストテストテストテスト"), true);
        session.harness = "測試測試測試".into();
        let mut p = ResumePicker::new(vec![session]);
        p.now = 1_700_000_000_001;
        for w in 17..=100 {
            let lines = p.render_lines(w);
            for line in &lines {
                assert!(line.width() <= w as usize, "{w} {line}");
            }
            assert!(lines[1].to_string().contains("running"));
            assert!(lines.last().unwrap().to_string().contains("Esc"));
        }
    }

    #[test]
    fn picker_esc_cancels_without_resuming() {
        let mut p = ResumePicker::new(vec![sample("a111", None, Some("hi"), true)]);
        assert_eq!(
            p.handle_key(key(KeyCode::Esc), None),
            ResumePickerOutcome::Cancel
        );
    }
}
