//! The diff panel's state, keys, and mouse wheel handling. Ctrl-G or `/diff`
//! opens it; while it is open it takes every key, and Esc, Ctrl-G, or Ctrl-C
//! closes it.

use std::cell::{Cell, Ref};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use super::diff_files::{ChangedFile, SessionDiffs};
use super::review::{Cache, Review, View};

/// Rows or file items scrolled per mouse wheel notch.
const WHEEL_STEP: usize = 3;
/// Columns panned per Left/Right keypress in unwrapped mode.
const H_SCROLL_STEP: usize = 4;

/// The part of the panel that Up and Down move in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    List,
    Diff,
}

#[derive(Debug)]
pub struct DiffPanel {
    cache: Cache,
    pub(super) view: View,
    open: bool,
    selected: usize,
    focus: Focus,
    /// The first visual diff row shown.
    scroll: Cell<usize>,
    /// Horizontal column offset when soft-wrap is off.
    h_scroll: Cell<usize>,
    /// Whether diff lines soft-wrap to the diff pane width.
    wrap: bool,
    /// Diff rows shown by the last drawing: the page for PgUp and PgDn.
    page: Cell<usize>,
    /// Content width of the diff pane from the last drawing (0 if unrendered).
    diff_width: Cell<u16>,
    /// Screen rect of the file list from the last drawing.
    list_rect: Cell<Rect>,
    /// Screen rect of the diff pane from the last drawing.
    diff_rect: Cell<Rect>,
}

impl Default for DiffPanel {
    fn default() -> Self {
        Self {
            cache: Cache::default(),
            view: View::Diff,
            open: false,
            selected: 0,
            focus: Focus::List,
            scroll: Cell::new(0),
            h_scroll: Cell::new(0),
            wrap: true,
            page: Cell::new(0),
            diff_width: Cell::new(0),
            list_rect: Cell::new(Rect::default()),
            diff_rect: Cell::new(Rect::default()),
        }
    }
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
        self.scroll.get()
    }

    pub fn h_scroll(&self) -> usize {
        self.h_scroll.get()
    }

    pub fn wrap(&self) -> bool {
        self.wrap
    }

    /// Use the same offsets for display and input after a resize, a wrap
    /// change or an update that shortens the file.
    pub(super) fn review(&self, file: &ChangedFile) -> Ref<'_, Review> {
        let render = || self.cache.get(file, self.view, self.diff_width.get(), self.wrap, self.h_scroll());
        let mut review = render();
        if self.h_scroll() > review.layout.max_h_scroll {
            self.h_scroll.set(review.layout.max_h_scroll);
            drop(review);
            review = render();
        }
        let last = review.layout.total_rows.saturating_sub(self.page.get().max(1));
        self.scroll.set(self.scroll().min(last));
        review
    }

    /// Records how many diff rows the drawing showed.
    pub fn set_page(&self, rows: usize) {
        self.page.set(rows.max(1));
    }

    /// Records the rendered rects and diff content width for wrapping and
    /// mouse-wheel hit-testing.
    pub fn set_layout(&self, list: Rect, diff: Rect, content_width: u16) {
        self.page.set(usize::from(diff.height).max(1));
        self.diff_width.set(content_width);
        self.list_rect.set(list);
        self.diff_rect.set(diff);
    }

    /// Opens the panel on the first file; false when the session changed no
    /// file, so the panel stays closed. Single-file diffs focus the diff pane
    /// immediately; multi-file diffs start in the file list.
    pub fn open(&mut self, files: &SessionDiffs) -> bool {
        if files.is_empty() {
            return false;
        }
        let focus = if files.files().len() == 1 { Focus::Diff } else { Focus::List };
        *self = Self {
            open: true,
            focus,
            page: Cell::new(self.page.get()),
            diff_width: Cell::new(self.diff_width.get()),
            list_rect: Cell::new(self.list_rect.get()),
            diff_rect: Cell::new(self.diff_rect.get()),
            ..Self::default()
        };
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
        let file = &files.files()[self.selected];
        let page = self.page.get().max(1);
        if !ctrl && matches!(key.code, KeyCode::Char('b' | 'a' | 'd')) {
            self.view = match key.code {
                KeyCode::Char('b') => View::Before,
                KeyCode::Char('a') => View::After,
                _ => View::Diff,
            };
            self.focus = Focus::Diff;
            self.scroll.set(0);
            self.h_scroll.set(0);
            return;
        }
        let layout = self.review(file).layout.clone();
        let last = layout.total_rows.saturating_sub(page);
        match key.code {
            KeyCode::Esc => self.close(),
            KeyCode::Char('g' | 'c') if ctrl => self.close(),
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = if self.focus == Focus::List { Focus::Diff } else { Focus::List };
            }
            KeyCode::Enter if self.focus == Focus::List => {
                self.focus = Focus::Diff;
            }
            KeyCode::Up | KeyCode::Char('k') if !ctrl => match self.focus {
                Focus::List => self.select(self.selected.saturating_sub(1)),
                Focus::Diff => self.scroll.set(self.scroll().saturating_sub(1)),
            },
            KeyCode::Down | KeyCode::Char('j') if !ctrl => match self.focus {
                Focus::List => self.select((self.selected + 1).min(count - 1)),
                Focus::Diff => self.scroll.set((self.scroll() + 1).min(last)),
            },
            KeyCode::PageUp => self.scroll.set(self.scroll().saturating_sub(page)),
            KeyCode::PageDown => self.scroll.set((self.scroll() + page).min(last)),
            KeyCode::Char('g') | KeyCode::Home if !ctrl && self.focus == Focus::Diff => {
                self.scroll.set(0);
            }
            KeyCode::Char('G') | KeyCode::End if !ctrl && self.focus == Focus::Diff => {
                self.scroll.set(last);
            }
            KeyCode::Char('w') if !ctrl => {
                self.wrap = !self.wrap;
                self.h_scroll.set(0);
                drop(self.review(file));
            }
            KeyCode::Left if !ctrl && !self.wrap => {
                self.h_scroll.set(self.h_scroll().saturating_sub(H_SCROLL_STEP));
            }
            KeyCode::Right if !ctrl && !self.wrap => {
                self.h_scroll.set((self.h_scroll() + H_SCROLL_STEP).min(layout.max_h_scroll));
            }
            KeyCode::Char('n') if !ctrl => {
                if let Some(row) = layout.hunk_rows.into_iter().find(|&r| r > self.scroll()) {
                    self.scroll.set(row.min(last));
                }
            }
            KeyCode::Char('p') if !ctrl => {
                if let Some(row) = layout.hunk_rows.into_iter().rev().find(|&r| r < self.scroll()) {
                    self.scroll.set(row);
                }
            }
            _ => {}
        }
    }

    /// Handles mouse-wheel scrolling while the panel is open. Returns `true`
    /// when a scroll event was handled so the caller knows to redraw.
    pub fn mouse(&mut self, mouse: MouseEvent, files: &SessionDiffs) -> bool {
        let list = self.list_rect.get();
        if mouse.kind == MouseEventKind::Down(crossterm::event::MouseButton::Left)
            && rect_contains(list, mouse.column, mouse.row)
        {
            let top = self.selected.saturating_sub(usize::from(list.height.saturating_sub(1)));
            let index = top + usize::from(mouse.row - list.y);
            if index < files.files().len() {
                self.select(index);
                self.focus = Focus::Diff;
            }
            return true;
        }
        let up = match mouse.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            _ => return false,
        };
        let count = files.files().len();
        if count == 0 {
            self.close();
            return true;
        }
        self.selected = self.selected.min(count - 1);
        let list_rect = self.list_rect.get();
        let diff_rect = self.diff_rect.get();
        if rect_contains(list_rect, mouse.column, mouse.row) {
            let next = if up {
                self.selected.saturating_sub(WHEEL_STEP)
            } else {
                (self.selected + WHEEL_STEP).min(count - 1)
            };
            self.select(next);
            return true;
        }
        let unrendered = list_rect.width == 0 && diff_rect.width == 0;
        if rect_contains(diff_rect, mouse.column, mouse.row) || unrendered {
            let file = &files.files()[self.selected];
            let page = self.page.get().max(1);
            let last = self.review(file).layout
                .total_rows
                .saturating_sub(page);
            if up {
                self.scroll.set(self.scroll().saturating_sub(WHEEL_STEP));
            } else {
                self.scroll.set((self.scroll() + WHEEL_STEP).min(last));
            }
            return true;
        }
        false
    }

    fn select(&mut self, index: usize) {
        if index != self.selected {
            self.selected = index;
            self.scroll.set(0);
            self.h_scroll.set(0);
        }
    }
}

fn rect_contains(r: Rect, col: u16, row: u16) -> bool {
    r.width > 0
        && r.height > 0
        && col >= r.x
        && col < r.x.saturating_add(r.width)
        && row >= r.y
        && row < r.y.saturating_add(r.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn press(p: &mut DiffPanel, files: &SessionDiffs, code: KeyCode) {
        p.key(KeyEvent::new(code, KeyModifiers::NONE), files);
    }

    fn wheel(p: &mut DiffPanel, files: &SessionDiffs, kind: MouseEventKind, col: u16, row: u16) -> bool {
        p.mouse(
            MouseEvent { kind, column: col, row, modifiers: KeyModifiers::NONE },
            files,
        )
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

    fn single_file_session(lines: usize) -> SessionDiffs {
        let new: String = (1..=lines).map(|i| format!("line {i} with content\n")).collect();
        let mut d = SessionDiffs::default();
        d.note(&json!({"content": [{"type": "diff", "path": "README.md", "newText": new}]}));
        d
    }

    #[test]
    fn opens_only_when_files_changed() {
        let mut p = DiffPanel::default();
        assert!(!p.open(&SessionDiffs::default()));
        assert!(!p.is_open());
        assert!(p.open(&session()));
        assert!(p.is_open());
        assert_eq!(p.focus(), Focus::List);
    }

    #[test]
    fn single_file_defaults_focus_to_diff_and_enter_focuses_diff_in_multi_file() {
        let one = single_file_session(20);
        let mut p = DiffPanel::default();
        assert!(p.open(&one));
        assert_eq!(p.focus(), Focus::Diff);
        assert!(p.wrap());

        let many = session();
        assert!(p.open(&many));
        assert_eq!(p.focus(), Focus::List);
        press(&mut p, &many, KeyCode::Enter);
        assert_eq!(p.focus(), Focus::Diff);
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
    fn g_and_big_g_jump_to_top_and_bottom_and_w_toggles_wrap() {
        let files = single_file_session(30);
        let mut p = DiffPanel::default();
        p.open(&files);
        p.set_layout(Rect::new(0, 1, 20, 10), Rect::new(22, 1, 40, 10), 39);
        assert_eq!(p.focus(), Focus::Diff);

        press(&mut p, &files, KeyCode::Char('G'));
        let expected_last = files.files()[0].diff.rows() - 10;
        assert_eq!(p.scroll(), expected_last);

        press(&mut p, &files, KeyCode::Char('g'));
        assert_eq!(p.scroll(), 0);

        assert!(p.wrap());
        press(&mut p, &files, KeyCode::Char('w'));
        assert!(!p.wrap());
        press(&mut p, &files, KeyCode::Right);
        assert_eq!(p.h_scroll(), 0, "short lines have no horizontal overflow");
        press(&mut p, &files, KeyCode::Char('w'));
        assert!(p.wrap());
    }

    #[test]
    fn mouse_wheel_scrolls_diff_or_list_by_three() {
        let mut d = SessionDiffs::default();
        let files_json: Vec<_> = (0..6)
            .map(|i| json!({"type": "diff", "path": format!("f{i}.rs"), "newText": (1..=30).map(|l| format!("{l}\n")).collect::<String>()}))
            .collect();
        d.note(&json!({"content": files_json}));

        let mut p = DiffPanel::default();
        p.open(&d);
        p.set_layout(Rect::new(0, 1, 20, 10), Rect::new(22, 1, 50, 10), 49);

        // Wheel over diff area scrolls diff by 3.
        assert!(wheel(&mut p, &d, MouseEventKind::ScrollDown, 30, 5));
        assert_eq!((p.selected(), p.scroll()), (0, 3));
        assert!(wheel(&mut p, &d, MouseEventKind::ScrollUp, 30, 5));
        assert_eq!(p.scroll(), 0);

        // Wheel over list area scrolls file list by 3.
        assert!(wheel(&mut p, &d, MouseEventKind::ScrollDown, 5, 5));
        assert_eq!(p.selected(), 3);
        assert!(wheel(&mut p, &d, MouseEventKind::ScrollUp, 5, 5));
        assert_eq!(p.selected(), 0);

        // Wheel outside both rects is ignored.
        assert!(!wheel(&mut p, &d, MouseEventKind::ScrollDown, 5, 0));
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
