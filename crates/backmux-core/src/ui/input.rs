//! Multi-line input buffer and history navigation for the Backmux interface.

use std::cell::Cell;

use super::input_edit::EditState;
use super::input_wrap::{byte_col_for_visual_col, wrap_input};

const MAX_HISTORY_ENTRIES: usize = 500;

/// Multi-line text input with cursor movement, history, readline editing, and
/// `Esc Esc` clear.
#[derive(Debug, Clone)]
pub struct InputState {
    pub(super) lines: Vec<String>,
    pub(super) row: usize,
    pub(super) col: usize,
    scroll_top: Cell<usize>,
    pub(super) history: Vec<String>,
    pub(super) history_idx: Option<usize>,
    pub(super) draft: Option<String>,
    pub(super) pending_esc: bool,
    pub(super) edit: EditState,
}

impl Default for InputState {
    fn default() -> Self {
        Self::new()
    }
}

impl InputState {
    /// Creates an empty single-line input state.
    pub fn new() -> Self {
        Self {
            lines: vec![String::new()],
            row: 0,
            col: 0,
            scroll_top: Cell::new(0),
            history: Vec::new(),
            history_idx: None,
            draft: None,
            pending_esc: false,
            edit: EditState::default(),
        }
    }

    /// Returns true when the input contains no characters across all lines.
    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    /// Returns all input lines.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Returns the number of lines currently in the input buffer.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Returns the full input text joined by `\n`.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// Returns the cursor `(row, byte_col)` in the input buffer.
    pub fn cursor(&self) -> (usize, usize) {
        (self.row, self.col)
    }

    /// Returns the text of the active line containing the cursor.
    pub fn current_line(&self) -> &str {
        &self.lines[self.row]
    }

    /// Returns the in-memory prompt history (oldest first, newest last).
    pub fn history(&self) -> &[String] {
        &self.history
    }

    /// Returns true while navigating previous entries with `Up`/`Down`.
    pub fn in_history_mode(&self) -> bool {
        self.history_idx.is_some()
    }

    /// Loads persisted prompt history (bounded to the most recent entries).
    pub fn set_history(&mut self, mut entries: Vec<String>) {
        if entries.len() > MAX_HISTORY_ENTRIES {
            let drain = entries.len() - MAX_HISTORY_ENTRIES;
            entries.drain(..drain);
        }
        self.history = entries;
        self.history_idx = None;
    }

    /// Replaces the entire input buffer with `text` and moves the cursor to the end.
    pub fn set_text(&mut self, text: &str) {
        self.reset_esc();
        self.leave_history_mode();
        self.begin_edit();
        self.load_text(text);
    }

    /// Restores `text` and `(row, col)` cursor position without recording undo
    /// (used when cancelling `Ctrl-R` reverse search).
    pub fn restore_text_and_cursor(&mut self, text: &str, row: usize, col: usize) {
        self.reset_esc();
        self.leave_history_mode();
        self.edit.clear_yank();
        self.load_text(text);
        self.row = row.min(self.lines.len() - 1);
        let max_col = self.lines[self.row].len();
        let mut c = col.min(max_col);
        while c > 0 && !self.lines[self.row].is_char_boundary(c) {
            c -= 1;
        }
        self.col = c;
    }

    /// Replaces `start_byte..end_byte` on the active line with `replacement` and
    /// moves the cursor to the end of the inserted text.
    pub fn replace_range_on_current_line(
        &mut self,
        start_byte: usize,
        end_byte: usize,
        replacement: &str,
    ) {
        self.reset_esc();
        self.leave_history_mode();
        let valid = {
            let line = &self.lines[self.row];
            start_byte <= end_byte
                && end_byte <= line.len()
                && line.is_char_boundary(start_byte)
                && line.is_char_boundary(end_byte)
        };
        if valid {
            self.begin_edit();
            self.lines[self.row].replace_range(start_byte..end_byte, replacement);
            self.col = start_byte + replacement.len();
        }
    }

    /// Returns the cursor column in characters (Unicode scalar values) on the
    /// active line, used for terminal cursor placement.
    pub fn cursor_char_col(&self) -> usize {
        self.lines[self.row][..self.col].chars().count()
    }

    /// Clears the pending `Esc` state when any non-`Esc` key is pressed.
    pub fn reset_esc(&mut self) {
        self.pending_esc = false;
    }

    /// Handles an `Esc` keypress. A second consecutive `Esc` while the input
    /// is non-empty clears the buffer and returns `true`.
    pub fn press_esc(&mut self) -> bool {
        if self.is_empty() {
            self.pending_esc = false;
            return false;
        }
        if self.pending_esc {
            self.clear();
            return true;
        }
        self.pending_esc = true;
        false
    }

    /// Returns the number of visual rows occupied when wrapped to `inner_width`.
    pub fn wrapped_row_count(&self, inner_width: usize) -> usize {
        wrap_input(&self.lines, self.row, self.col, inner_width).rows.len()
    }

    /// Updates and returns the vertical scroll offset so `cursor_vrow` stays visible.
    pub fn adjust_scroll(&self, cursor_vrow: usize, visible_rows: usize, total_rows: usize) -> usize {
        let vis = visible_rows.max(1);
        let mut top = self.scroll_top.get();
        if cursor_vrow < top {
            top = cursor_vrow;
        } else if cursor_vrow >= top + vis {
            top = cursor_vrow + 1 - vis;
        }
        top = top.min(total_rows.saturating_sub(vis));
        self.scroll_top.set(top);
        top
    }

    /// Inserts a pasted string (normalizing `\r\n` and `\r` to `\n`) at the cursor.
    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.reset_esc();
        self.leave_history_mode();
        self.begin_edit();
        self.insert_str_raw(text);
    }

    pub(super) fn insert_str_raw(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut parts = normalized.split('\n');
        if let Some(first) = parts.next() {
            self.lines[self.row].insert_str(self.col, first);
            self.col += first.len();
        }
        for part in parts {
            let tail = self.lines[self.row].split_off(self.col);
            self.row += 1;
            self.col = part.len();
            let mut line = String::with_capacity(part.len() + tail.len());
            line.push_str(part);
            line.push_str(&tail);
            self.lines.insert(self.row, line);
        }
    }

    /// Inserts a single character at the cursor.
    pub fn insert_char(&mut self, c: char) {
        self.reset_esc();
        self.leave_history_mode();
        self.begin_edit();
        self.lines[self.row].insert(self.col, c);
        self.col += c.len_utf8();
    }

    /// Splits the current line at the cursor, inserting a newline.
    pub fn insert_newline(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        self.begin_edit();
        let tail = self.lines[self.row].split_off(self.col);
        self.row += 1;
        self.col = 0;
        self.lines.insert(self.row, tail);
    }

    /// Deletes the character before the cursor, or joins with the previous line.
    pub fn backspace(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        if self.col > 0 {
            self.begin_edit();
            let prev = prev_char_boundary(&self.lines[self.row], self.col);
            self.lines[self.row].replace_range(prev..self.col, "");
            self.col = prev;
        } else if self.row > 0 {
            self.begin_edit();
            let current = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].push_str(&current);
        } else {
            self.edit.clear_yank();
        }
    }

    /// Deletes the character at the cursor, or joins with the next line.
    pub fn delete(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        let line_len = self.lines[self.row].len();
        if self.col < line_len {
            self.begin_edit();
            let next = next_char_boundary(&self.lines[self.row], self.col);
            self.lines[self.row].replace_range(self.col..next, "");
        } else if self.row + 1 < self.lines.len() {
            self.begin_edit();
            let next_line = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next_line);
        } else {
            self.edit.clear_yank();
        }
    }

    /// Moves the cursor one character to the left, wrapping to the previous line.
    pub fn move_left(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        if self.col > 0 {
            self.col = prev_char_boundary(&self.lines[self.row], self.col);
        } else if self.row > 0 {
            self.row -= 1;
            self.col = self.lines[self.row].len();
        }
    }

    /// Moves the cursor one character to the right, wrapping to the next line.
    pub fn move_right(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        let line_len = self.lines[self.row].len();
        if self.col < line_len {
            self.col = next_char_boundary(&self.lines[self.row], self.col);
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
    }

    /// Moves the cursor to the start of the current line.
    pub fn move_home(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        self.col = 0;
    }

    /// Moves the cursor to the end of the current line.
    pub fn move_end(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        self.col = self.lines[self.row].len();
    }

    /// Moves up one visual row inside wrapped input, or navigates to the previous
    /// history entry when on the top visual row.
    pub fn move_up_wrapped(&mut self, inner_width: usize) {
        self.reset_esc();
        self.edit.clear_yank();
        let wrapped = wrap_input(&self.lines, self.row, self.col, inner_width);
        if wrapped.cursor_vrow > 0 {
            let target = &wrapped.rows[wrapped.cursor_vrow - 1];
            self.row = target.logical_row;
            self.col = byte_col_for_visual_col(&self.lines[self.row], target, wrapped.cursor_vcol);
            return;
        }
        self.history_prev();
    }

    /// Moves down one visual row inside wrapped input, or navigates to the next
    /// history entry when on the bottom visual row.
    pub fn move_down_wrapped(&mut self, inner_width: usize) {
        self.reset_esc();
        self.edit.clear_yank();
        let wrapped = wrap_input(&self.lines, self.row, self.col, inner_width);
        if wrapped.cursor_vrow + 1 < wrapped.rows.len() {
            let target = &wrapped.rows[wrapped.cursor_vrow + 1];
            self.row = target.logical_row;
            self.col = byte_col_for_visual_col(&self.lines[self.row], target, wrapped.cursor_vcol);
            return;
        }
        self.history_next();
    }

    /// Moves up one line inside multi-line input, or navigates to the previous
    /// history entry when on the first line (or when the input is empty).
    pub fn move_up(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        if self.row > 0 {
            let target_chars = self.cursor_char_col();
            self.row -= 1;
            self.col = byte_index_for_char_col(&self.lines[self.row], target_chars);
            return;
        }
        self.history_prev();
    }

    /// Moves down one line inside multi-line input, or navigates to the next
    /// history entry when on the last line (or when the input is empty).
    pub fn move_down(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        if self.row + 1 < self.lines.len() {
            let target_chars = self.cursor_char_col();
            self.row += 1;
            self.col = byte_index_for_char_col(&self.lines[self.row], target_chars);
            return;
        }
        self.history_next();
    }

    /// Clears the input buffer and resets history navigation state (undoable).
    pub fn clear(&mut self) {
        if !self.is_empty() {
            self.begin_edit();
        } else {
            self.edit.clear_yank();
        }
        self.clear_raw();
    }

    fn clear_raw(&mut self) {
        self.lines.clear();
        self.lines.push(String::new());
        self.row = 0;
        self.col = 0;
        self.scroll_top.set(0);
        self.history_idx = None;
        self.draft = None;
        self.pending_esc = false;
    }

    /// Submits the current input. Records non-empty text in history, clears
    /// the buffer, and returns the submitted text (`None` if blank).
    pub fn submit(&mut self) -> Option<String> {
        let raw = self.text();
        self.clear_raw();
        self.edit.clear_undo();
        if raw.trim().is_empty() {
            return None;
        }
        if self.history.last().map(String::as_str) != Some(raw.as_str()) {
            if self.history.len() >= MAX_HISTORY_ENTRIES {
                let drain = self.history.len() + 1 - MAX_HISTORY_ENTRIES;
                self.history.drain(..drain);
            }
            self.history.push(raw.clone());
        }
        Some(raw)
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => {
                self.draft = Some(self.text());
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_idx = Some(next_idx);
        let entry = self.history[next_idx].clone();
        self.load_text(&entry);
    }

    fn history_next(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 < self.history.len() {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            let entry = self.history[next_idx].clone();
            self.load_text(&entry);
        } else {
            self.history_idx = None;
            let draft = self.draft.take().unwrap_or_default();
            self.load_text(&draft);
        }
    }

    pub(super) fn leave_history_mode(&mut self) {
        self.history_idx = None;
        self.draft = None;
    }

    fn load_text(&mut self, text: &str) {
        self.lines = text.split('\n').map(String::from).collect();
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = self.lines.len() - 1;
        self.col = self.lines[self.row].len();
    }
}

fn prev_char_boundary(s: &str, byte_idx: usize) -> usize {
    s[..byte_idx]
        .char_indices()
        .next_back()
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn next_char_boundary(s: &str, byte_idx: usize) -> usize {
    s[byte_idx..]
        .chars()
        .next()
        .map(|c| byte_idx + c.len_utf8())
        .unwrap_or(s.len())
}

fn byte_index_for_char_col(s: &str, char_col: usize) -> usize {
    s.char_indices()
        .nth(char_col)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}
