//! The diff panel's state and keys. Ctrl-G or `/diff` opens it; while it is
//! open it takes every key, and Esc, Ctrl-G, or Ctrl-C closes it.

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::diff_files::SessionDiffs;

/// The part of the panel that Up and Down move in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    List,
    Diff,
}

#[derive(Debug, Default)]
pub struct DiffPanel {
    open: bool,
    selected: usize,
    focus: Focus,
    /// The first diff row shown.
    scroll: usize,
    /// Diff rows shown by the last drawing: the page for PgUp and PgDn.
    page: Cell<usize>,
}

impl DiffPanel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn focus(&self) -> Focus {
        self.focus
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// Records how many diff rows the drawing showed.
    pub fn set_page(&self, rows: usize) {
        self.page.set(rows.max(1));
    }

    /// Opens the panel on the first file; false when the session changed no
    /// file, so the panel stays closed.
    pub fn open(&mut self, files: &SessionDiffs) -> bool {
        if files.is_empty() {
            return false;
        }
        *self = Self { open: true, page: Cell::new(self.page.get()), ..Self::default() };
        true
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    /// A key while the panel is open. Every key is taken.
    pub fn key(&mut self, key: KeyEvent, files: &SessionDiffs) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let count = files.files().len();
        if count == 0 {
            self.close();
            return;
        }
        self.selected = self.selected.min(count - 1);
        let diff = &files.files()[self.selected].diff;
        let last = diff.rows().saturating_sub(self.page.get().max(1));
        match key.code {
            KeyCode::Esc => self.close(),
            KeyCode::Char('g' | 'c') if ctrl => self.close(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::List { Focus::Diff } else { Focus::List };
            }
            KeyCode::Up | KeyCode::Char('k') if !ctrl => match self.focus {
                Focus::List => self.select(self.selected.saturating_sub(1)),
                Focus::Diff => self.scroll = self.scroll.saturating_sub(1),
            },
            KeyCode::Down | KeyCode::Char('j') if !ctrl => match self.focus {
                Focus::List => self.select((self.selected + 1).min(count - 1)),
                Focus::Diff => self.scroll = (self.scroll + 1).min(last),
            },
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(self.page.get().max(1)),
            KeyCode::PageDown => self.scroll = (self.scroll + self.page.get().max(1)).min(last),
            KeyCode::Char('n') if !ctrl => {
                if let Some(row) = diff.hunk_rows().into_iter().find(|&r| r > self.scroll) {
                    self.scroll = row.min(last);
                }
            }
            KeyCode::Char('p') if !ctrl => {
                if let Some(row) = diff.hunk_rows().into_iter().rev().find(|&r| r < self.scroll) {
                    self.scroll = row;
                }
            }
            _ => {}
        }
    }

    fn select(&mut self, index: usize) {
        if index != self.selected {
            self.selected = index;
            self.scroll = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn press(p: &mut DiffPanel, files: &SessionDiffs, code: KeyCode) {
        p.key(KeyEvent::new(code, KeyModifiers::NONE), files);
    }

    fn session() -> SessionDiffs {
        let old: String = (1..=40).map(|i| format!("{i}\n")).collect();
        let new = old.replacen("\n2\n", "\ntwo\n", 1).replacen("\n30\n", "\nthirty\n", 1);
        let mut d = SessionDiffs::default();
        d.note(&json!({"content": [
            {"type": "diff", "path": "a.rs", "oldText": old, "newText": new},
            {"type": "diff", "path": "b.rs", "newText": "x\n"}]}));
        d
    }

    #[test]
    fn opens_only_when_files_changed() {
        let mut p = DiffPanel::default();
        assert!(!p.open(&SessionDiffs::default()));
        assert!(!p.is_open());
        assert!(p.open(&session()));
        assert!(p.is_open());
    }

    #[test]
    fn up_down_select_files_and_tab_moves_them_to_the_diff() {
        let files = session();
        let mut p = DiffPanel::default();
        p.open(&files);
        p.set_page(4);
        press(&mut p, &files, KeyCode::Down);
        assert_eq!(p.selected(), 1);
        press(&mut p, &files, KeyCode::Char('j'));
        assert_eq!(p.selected(), 1, "the last file stays selected");
        press(&mut p, &files, KeyCode::Char('k'));
        assert_eq!(p.selected(), 0);
        press(&mut p, &files, KeyCode::Tab);
        assert_eq!(p.focus(), Focus::Diff);
        press(&mut p, &files, KeyCode::Down);
        assert_eq!((p.selected(), p.scroll()), (0, 1));
        press(&mut p, &files, KeyCode::Up);
        press(&mut p, &files, KeyCode::Up);
        assert_eq!(p.scroll(), 0);
    }

    #[test]
    fn n_and_p_move_between_hunks_and_pages_stop_at_the_end() {
        let files = session();
        let rows = files.files()[0].diff.hunk_rows();
        assert_eq!(rows.len(), 2);
        let mut p = DiffPanel::default();
        p.open(&files);
        p.set_page(3);
        press(&mut p, &files, KeyCode::Char('n'));
        assert_eq!(p.scroll(), rows[1]);
        press(&mut p, &files, KeyCode::Char('p'));
        assert_eq!(p.scroll(), 0);
        for _ in 0..10 {
            press(&mut p, &files, KeyCode::PageDown);
        }
        assert_eq!(p.scroll(), files.files()[0].diff.rows() - 3);
        press(&mut p, &files, KeyCode::PageUp);
        assert_eq!(p.scroll(), files.files()[0].diff.rows() - 6);
    }

    #[test]
    fn esc_and_ctrl_g_close() {
        let files = session();
        let mut p = DiffPanel::default();
        p.open(&files);
        press(&mut p, &files, KeyCode::Esc);
        assert!(!p.is_open());
        p.open(&files);
        p.key(KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL), &files);
        assert!(!p.is_open());
    }
}
