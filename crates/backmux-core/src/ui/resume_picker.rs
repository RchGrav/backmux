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

use super::session_mgr::{format_relative_time, load_session_preview, now_ms, FolderSession};

fn truncate_display(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Result of handling a key in `ResumePicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumePickerOutcome {
    Stay,
    Cancel,
    Resume(FolderSession),
}

/// Interactive `/resume` picker state.
#[derive(Debug, Clone)]
pub struct ResumePicker {
    all: Vec<FolderSession>,
    filtered: Vec<usize>,
    selected: usize,
    filter: String,
    preview_open: bool,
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
            preview_open: false,
            preview_broker_id: None,
            preview_lines: Vec::new(),
            now: now_ms(),
        }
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

    fn refresh_preview(&mut self, store: Option<&Path>) {
        if !self.preview_open {
            return;
        }
        let Some(sel) = self.selected_session() else {
            self.preview_broker_id = None;
            self.preview_lines.clear();
            return;
        };
        if self.preview_broker_id.as_deref() == Some(sel.broker_id.as_str()) {
            return;
        }
        let id = sel.broker_id.clone();
        if id.contains(':') {
            self.preview_lines = vec![id.clone(), sel.display_title(), "Enter starts a fresh continuation.".into()];
            self.preview_broker_id = Some(id);
            return;
        }
        self.preview_lines = match store {
            Some(st) => load_session_preview(st, &id, 6),
            None => vec!["(Preview unavailable)".to_string()],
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
                self.preview_open = !self.preview_open;
                if self.preview_open {
                    self.preview_broker_id = None;
                    self.refresh_preview(store);
                }
            }
            KeyCode::Tab => {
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

    /// Renders the picker as inline popup lines for `width`.
    pub fn render_lines(&self, width: u16) -> Vec<Line<'static>> {
        let w = usize::from(width).max(20);
        let mut lines = Vec::new();
        let total = self.filtered.len();
        let pos_badge = if total == 0 {
            String::new()
        } else {
            format!(" · {}/{total}", (self.selected + 1).min(total))
        };
        let title_head = if self.filter.is_empty() {
            format!("Resume session{pos_badge}")
        } else {
            format!("Resume session{pos_badge} · filter: {}", self.filter)
        };
        lines.push(Line::from(Span::styled(
            truncate_display(&title_head, w),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));

        if self.filtered.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No matching sessions in this folder.",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(super::format_ui::styled_key_hints("Backspace Clear filter · Esc Close", " · "));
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
            .map(|&idx| self.all[idx].harness.chars().count())
            .max()
            .unwrap_or(6)
            .clamp(6, 16);
        let meta_fixed = 2 + harness_col + 3 + 8 + 3 + 8;
        let title_col = w.saturating_sub(2 + meta_fixed).clamp(12, 64);

        for (pos, &idx) in self.filtered[start..end].iter().enumerate() {
            let row_idx = start + pos;
            let s = &self.all[idx];
            let is_sel = row_idx == self.selected;
            let marker = if is_sel { "▸ " } else { "  " };
            let status = if s.broker_id.contains(':') {
                "continue"
            } else if s.running {
                "running"
            } else {
                "ended"
            };
            let age = format_relative_time(s.last_ts_ms, self.now);
            let title = truncate_display(&s.display_title(), title_col);
            let title_pad = " ".repeat(title_col.saturating_sub(super::input_wrap::display_width(&title)));
            let harness = truncate_display(&s.harness, harness_col);
            let harness_pad = " ".repeat(harness_col.saturating_sub(harness.chars().count()));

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
            lines.push(Line::from(vec![
                Span::styled(
                    marker,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{title}{title_pad}  "), title_style),
                Span::styled(
                    format!("{harness}{harness_pad} · "),
                    Style::default().fg(Color::Gray),
                ),
                Span::styled(format!("{status:<8}"), Style::default().fg(status_color)),
                Span::styled(format!(" · {age}"), Style::default().fg(Color::DarkGray)),
            ]));
        }

        if self.preview_open {
            lines.push(Line::from(Span::styled(
                "─ Preview ─",
                Style::default().fg(Color::DarkGray),
            )));
            for pline in &self.preview_lines {
                lines.push(Line::from(Span::styled(
                    truncate_display(&format!("  {pline}"), w),
                    Style::default().fg(Color::Gray),
                )));
            }
        }
        let hint_text = if self.filter.is_empty() {
            "Up/Down Select · Space Preview · Type Filter · Enter Resume · Esc Close"
        } else {
            "Backspace Clear · Space Preview · Enter Resume · Esc Close"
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
        assert_eq!(p.handle_key(key(KeyCode::Char('j')), None), ResumePickerOutcome::Stay);
        assert_eq!(p.selected_session().unwrap().broker_id, "b222");
        assert_eq!(p.handle_key(key(KeyCode::Char('k')), None), ResumePickerOutcome::Stay);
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
    fn picker_esc_cancels_without_resuming() {
        let mut p = ResumePicker::new(vec![sample("a111", None, Some("hi"), true)]);
        assert_eq!(p.handle_key(key(KeyCode::Esc), None), ResumePickerOutcome::Cancel);
    }
}
