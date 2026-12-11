//! `Ctrl-R` incremental reverse history search for `backmux interface`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::input::InputState;
use super::input_wrap::{char_display_width, display_width};

/// Outcome of handling a key while `Ctrl-R` reverse search is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchAction {
    Stay,
    /// `Enter`: accept the matched entry (if any) and submit it immediately.
    AcceptAndRun(Option<String>),
    /// `Tab` / `Right`: accept the matched entry into the input for editing.
    AcceptToInput(Option<String>),
    /// `Esc` / `Ctrl-G` / `Ctrl-C`: cancel search and restore pre-search input.
    Cancel {
        saved_text: String,
        saved_cursor: (usize, usize),
    },
}

/// Interactive reverse incremental history search state.
#[derive(Debug, Default, Clone)]
pub struct ReverseSearch {
    active: bool,
    query: String,
    saved_text: String,
    saved_cursor: (usize, usize),
    match_idx: Option<usize>,
}

impl ReverseSearch {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Opens reverse search, snapshotting the current input text and cursor.
    pub fn open(&mut self, input: &InputState) {
        self.active = true;
        self.query.clear();
        self.saved_text = input.text();
        self.saved_cursor = input.cursor();
        self.match_idx = find_match(input.history(), "", None);
    }

    /// Returns the currently matched history entry, if any.
    pub fn current_match<'a>(&self, history: &'a [String]) -> Option<&'a str> {
        self.match_idx
            .and_then(|idx| history.get(idx))
            .map(String::as_str)
    }

    /// Processes a key event while reverse search is active.
    pub fn handle_key(&mut self, key: KeyEvent, history: &[String]) -> SearchAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => self.cancel(),
            KeyCode::Char('g' | 'c') if ctrl => self.cancel(),
            KeyCode::Char('r') if ctrl => {
                if let Some(older) = find_match(history, &self.query, self.match_idx) {
                    self.match_idx = Some(older);
                }
                SearchAction::Stay
            }
            KeyCode::Enter if !ctrl && !alt => {
                let matched = self.current_match(history).map(str::to_string);
                self.active = false;
                SearchAction::AcceptAndRun(matched)
            }
            KeyCode::Tab | KeyCode::Right => {
                let matched = self.current_match(history).map(str::to_string);
                self.active = false;
                SearchAction::AcceptToInput(matched)
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.match_idx = find_match(history, &self.query, None);
                SearchAction::Stay
            }
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.match_idx = find_match(history, &self.query, None);
                SearchAction::Stay
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.query.push(c);
                self.match_idx = find_match(history, &self.query, None);
                SearchAction::Stay
            }
            _ => SearchAction::Stay,
        }
    }

    /// Renders the inline reverse-search bar above the input rule.
    pub fn render_lines(&self, history: &[String], width: u16) -> Vec<Line<'static>> {
        let max_w = usize::from(width.max(16));
        let matched = self.current_match(history);
        let prefix = if matched.is_some() || self.query.is_empty() {
            format!("(reverse-i-search)'{}': ", self.query)
        } else {
            format!("(failed reverse-i-search)'{}': ", self.query)
        };
        let preview = matched
            .map(|m| m.replace('\n', " ↵ "))
            .unwrap_or_default();
        let prefix_w = display_width(&prefix);
        let avail_preview = max_w.saturating_sub(prefix_w);
        let shown_preview = truncate_width(&preview, avail_preview);
        let shown_prefix = truncate_width(&prefix, max_w);
        let label_style = if matched.is_some() || self.query.is_empty() {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        };
        let row1 = Line::from(vec![
            Span::styled(shown_prefix, label_style),
            Span::raw(shown_preview),
        ]);
        let hint = truncate_width(
            "Enter run · Tab/Right edit · Ctrl-R older · Esc cancel",
            max_w,
        );
        let row2 = Line::from(Span::styled(hint, Style::default().fg(Color::DarkGray)));
        vec![row1, row2]
    }

    fn cancel(&mut self) -> SearchAction {
        self.active = false;
        SearchAction::Cancel {
            saved_text: std::mem::take(&mut self.saved_text),
            saved_cursor: self.saved_cursor,
        }
    }
}

/// Searches `history` backward for an entry containing `query`
/// (case-insensitively). When `before` is `Some(i)`, searches strictly older
/// indices `0..i`; otherwise searches all indices `0..history.len()`.
fn find_match(history: &[String], query: &str, before: Option<usize>) -> Option<usize> {
    if history.is_empty() {
        return None;
    }
    let end = before.unwrap_or(history.len()).min(history.len());
    if end == 0 {
        return None;
    }
    if query.is_empty() {
        return Some(end - 1);
    }
    let needle = query.to_lowercase();
    (0..end)
        .rev()
        .find(|&idx| history[idx].to_lowercase().contains(&needle))
}

fn truncate_width(s: &str, max_w: usize) -> String {
    if display_width(s) <= max_w {
        return s.to_string();
    }
    if max_w == 0 {
        return String::new();
    }
    if max_w == 1 {
        return "…".to_string();
    }
    let limit = max_w - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for c in s.chars() {
        let cw = char_display_width(c);
        if used + cw > limit {
            break;
        }
        out.push(c);
        used += cw;
    }
    out.push('…');
    out
}
