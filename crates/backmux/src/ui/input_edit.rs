//! Readline line-editing operations for `InputState`: kill ring (`Ctrl-K`,
//! `Ctrl-U`, `Ctrl-W`, `Alt-D`, `Ctrl-Y`, `Alt-Y`), word motion (`Alt-B`,
//! `Alt-F`), bounded undo (`Ctrl-_`), prompt stash (`Ctrl-S`), and `\`+Enter.

use super::input::InputState;

const MAX_KILL_RING: usize = 32;
const MAX_UNDO_STACK: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct YankSpan {
    start_row: usize,
    start_col: usize,
    end_row: usize,
    end_col: usize,
    ring_idx: usize,
}

/// Kill ring, undo stack, and prompt stash state owned by `InputState`.
#[derive(Debug, Clone, Default)]
pub(super) struct EditState {
    kill_ring: Vec<String>,
    last_yank: Option<YankSpan>,
    undo_stack: Vec<Snapshot>,
    stash: Option<String>,
}

/// Outcome of `Ctrl-S` stash/restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StashOutcome {
    Stashed,
    Restored,
    NoOp,
}

impl EditState {
    pub(super) fn clear_yank(&mut self) {
        self.last_yank = None;
    }

    pub(super) fn clear_undo(&mut self) {
        self.undo_stack.clear();
        self.last_yank = None;
    }

    pub(super) fn push_undo(&mut self, lines: &[String], row: usize, col: usize) {
        let snap = Snapshot {
            lines: lines.to_vec(),
            row,
            col,
        };
        if self.undo_stack.last() == Some(&snap) {
            return;
        }
        if self.undo_stack.len() >= MAX_UNDO_STACK {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
    }

    fn push_kill(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        if self.kill_ring.last().map(String::as_str) == Some(text.as_str()) {
            return;
        }
        if self.kill_ring.len() >= MAX_KILL_RING {
            self.kill_ring.remove(0);
        }
        self.kill_ring.push(text);
    }
}

impl InputState {
    pub(super) fn begin_edit(&mut self) {
        self.edit.clear_yank();
        self.edit.push_undo(&self.lines, self.row, self.col);
    }

    /// `Ctrl-K`: kills from the cursor to the end of the current line (or joins
    /// with the next line when already at the end of a line), pushing to the
    /// kill ring.
    pub fn kill_to_end(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        let line_len = self.lines[self.row].len();
        if self.col < line_len {
            self.begin_edit();
            let killed = self.lines[self.row].split_off(self.col);
            self.edit.push_kill(killed);
        } else if self.row + 1 < self.lines.len() {
            self.begin_edit();
            let next_line = self.lines.remove(self.row + 1);
            self.lines[self.row].push_str(&next_line);
            self.edit.push_kill("\n".to_string());
        } else {
            self.edit.clear_yank();
        }
    }

    /// `Ctrl-U`: kills from the start of the current line to the cursor (or
    /// joins with the previous line when at column 0 of a later line), pushing
    /// to the kill ring.
    pub fn kill_to_start(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        if self.col > 0 {
            self.begin_edit();
            let killed: String = self.lines[self.row].drain(..self.col).collect();
            self.col = 0;
            self.edit.push_kill(killed);
        } else if self.row > 0 {
            self.begin_edit();
            let current = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].push_str(&current);
            self.edit.push_kill("\n".to_string());
        } else {
            self.edit.clear_yank();
        }
    }

    /// `Ctrl-W`: kills the previous whitespace-delimited word on the current
    /// line (or joins with the previous line at column 0), pushing to the kill
    /// ring.
    pub fn kill_word_back(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        if self.col == 0 {
            if self.row > 0 {
                self.begin_edit();
                let current = self.lines.remove(self.row);
                self.row -= 1;
                self.col = self.lines[self.row].len();
                self.lines[self.row].push_str(&current);
                self.edit.push_kill("\n".to_string());
            } else {
                self.edit.clear_yank();
            }
            return;
        }
        let start = prev_unix_word_boundary(&self.lines[self.row], self.col);
        if start < self.col {
            self.begin_edit();
            let killed: String = self.lines[self.row].drain(start..self.col).collect();
            self.col = start;
            self.edit.push_kill(killed);
        } else {
            self.edit.clear_yank();
        }
    }

    /// `Alt-D`: kills from the cursor to the end of the next word, pushing to
    /// the kill ring.
    pub fn kill_word_forward(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        let line_len = self.lines[self.row].len();
        if self.col == line_len {
            if self.row + 1 < self.lines.len() {
                self.begin_edit();
                let next_line = self.lines.remove(self.row + 1);
                let end_in_next = next_word_boundary(&next_line, 0);
                let mut killed = String::from("\n");
                killed.push_str(&next_line[..end_in_next]);
                self.lines[self.row].push_str(&next_line[end_in_next..]);
                self.edit.push_kill(killed);
            } else {
                self.edit.clear_yank();
            }
            return;
        }
        let end = next_word_boundary(&self.lines[self.row], self.col);
        if end > self.col {
            self.begin_edit();
            let killed: String = self.lines[self.row].drain(self.col..end).collect();
            self.edit.push_kill(killed);
        } else {
            self.edit.clear_yank();
        }
    }

    /// `Alt-B`: moves the cursor backward to the start of the previous word.
    pub fn move_word_back(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        if self.col == 0 {
            if self.row > 0 {
                self.row -= 1;
                self.col = self.lines[self.row].len();
            }
            return;
        }
        self.col = prev_word_boundary(&self.lines[self.row], self.col);
    }

    /// `Alt-F`: moves the cursor forward to the end of the next word.
    pub fn move_word_forward(&mut self) {
        self.reset_esc();
        self.edit.clear_yank();
        let line_len = self.lines[self.row].len();
        if self.col == line_len {
            if self.row + 1 < self.lines.len() {
                self.row += 1;
                self.col = next_word_boundary(&self.lines[self.row], 0);
            }
            return;
        }
        self.col = next_word_boundary(&self.lines[self.row], self.col);
    }

    /// `Ctrl-Y`: yanks the most recent entry from the kill ring at the cursor.
    pub fn yank(&mut self) {
        self.reset_esc();
        self.leave_history_mode();
        let Some(text) = self.edit.kill_ring.last().cloned() else {
            self.edit.clear_yank();
            return;
        };
        let ring_idx = self.edit.kill_ring.len() - 1;
        self.begin_edit();
        let start_row = self.row;
        let start_col = self.col;
        self.insert_str_raw(&text);
        self.edit.last_yank = Some(YankSpan {
            start_row,
            start_col,
            end_row: self.row,
            end_col: self.col,
            ring_idx,
        });
    }

    /// `Alt-Y`: immediately after `Ctrl-Y` or another `Alt-Y`, replaces the
    /// last yanked text with the next older entry in the kill ring.
    pub fn yank_pop(&mut self) -> bool {
        self.reset_esc();
        let Some(span) = self.edit.last_yank else {
            return false;
        };
        if self.edit.kill_ring.len() <= 1 {
            return false;
        }
        let next_idx = if span.ring_idx == 0 {
            self.edit.kill_ring.len() - 1
        } else {
            span.ring_idx - 1
        };
        let replacement = self.edit.kill_ring[next_idx].clone();
        self.edit.push_undo(&self.lines, self.row, self.col);
        self.delete_span(span.start_row, span.start_col, span.end_row, span.end_col);
        self.insert_str_raw(&replacement);
        self.edit.last_yank = Some(YankSpan {
            start_row: span.start_row,
            start_col: span.start_col,
            end_row: self.row,
            end_col: self.col,
            ring_idx: next_idx,
        });
        true
    }

    /// `Ctrl-_` (or `Ctrl-/`): restores the previous edit snapshot from the
    /// bounded undo stack. Returns `true` when an edit was undone.
    pub fn undo(&mut self) -> bool {
        self.reset_esc();
        self.leave_history_mode();
        self.edit.clear_yank();
        let Some(snap) = self.edit.undo_stack.pop() else {
            return false;
        };
        self.lines = snap.lines;
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = snap.row.min(self.lines.len() - 1);
        self.col = snap.col.min(self.lines[self.row].len());
        true
    }

    /// `Ctrl-S`: stashes non-empty input (clearing the buffer), or restores a
    /// stashed prompt when the input is empty.
    pub fn stash_or_restore(&mut self) -> StashOutcome {
        self.reset_esc();
        self.leave_history_mode();
        self.edit.clear_yank();
        if !self.is_empty() {
            let text = self.text();
            self.edit.stash = Some(text);
            self.clear();
            StashOutcome::Stashed
        } else if let Some(stashed) = self.edit.stash.take() {
            self.set_text(&stashed);
            StashOutcome::Restored
        } else {
            StashOutcome::NoOp
        }
    }

    /// Returns true when a stashed prompt is waiting to be restored.
    pub fn has_stash(&self) -> bool {
        self.edit.stash.is_some()
    }

    /// Returns true when the character immediately before the cursor is `\`.
    pub fn ends_with_backslash_at_cursor(&self) -> bool {
        self.col > 0 && self.lines[self.row][..self.col].ends_with('\\')
    }

    /// Removes the `\` immediately before the cursor and inserts a newline.
    pub fn backslash_newline(&mut self) {
        if !self.ends_with_backslash_at_cursor() {
            return;
        }
        self.reset_esc();
        self.leave_history_mode();
        self.begin_edit();
        self.lines[self.row].replace_range((self.col - 1)..self.col, "");
        self.col -= 1;
        let tail = self.lines[self.row].split_off(self.col);
        self.row += 1;
        self.col = 0;
        self.lines.insert(self.row, tail);
    }

    fn delete_span(&mut self, sr: usize, sc: usize, er: usize, ec: usize) {
        if sr >= self.lines.len() || er >= self.lines.len() || sr > er {
            return;
        }
        let sc = sc.min(self.lines[sr].len());
        let ec = ec.min(self.lines[er].len());
        if sr == er {
            if sc <= ec {
                self.lines[sr].replace_range(sc..ec, "");
            }
        } else {
            let tail = self.lines[er][ec..].to_string();
            self.lines[sr].truncate(sc);
            self.lines[sr].push_str(&tail);
            self.lines.drain((sr + 1)..=er);
        }
        self.row = sr;
        self.col = sc;
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_unix_word_boundary(line: &str, col: usize) -> usize {
    let mut idx = col;
    for (i, c) in line[..col].char_indices().rev() {
        if !c.is_whitespace() {
            break;
        }
        idx = i;
    }
    for (i, c) in line[..idx].char_indices().rev() {
        if c.is_whitespace() {
            break;
        }
        idx = i;
    }
    idx
}

fn prev_word_boundary(line: &str, col: usize) -> usize {
    let mut idx = col;
    for (i, c) in line[..col].char_indices().rev() {
        if is_word_char(c) {
            break;
        }
        idx = i;
    }
    for (i, c) in line[..idx].char_indices().rev() {
        if !is_word_char(c) {
            break;
        }
        idx = i;
    }
    idx
}

fn next_word_boundary(line: &str, col: usize) -> usize {
    let mut idx = col;
    let mut saw_word = false;
    for (rel, c) in line[col..].char_indices() {
        if is_word_char(c) {
            saw_word = true;
            idx = col + rel + c.len_utf8();
        } else if saw_word {
            return col + rel;
        } else {
            idx = col + rel + c.len_utf8();
        }
    }
    idx
}
