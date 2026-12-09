//! Primary-screen inline viewport lifecycle and height transitions.
//!
//! When a tall inline panel closes or shrinks, `Terminal::clear()` leaves the
//! cursor at the top of the old viewport. Recreating `Viewport::Inline` from
//! that row leaves blank rows below the status line whenever the old viewport
//! had reached the bottom of the terminal. `InlineTerminal` clears the old
//! region, repositions the cursor so a bottom-anchored viewport stays pinned
//! to the bottom row, and tracks vacated rows above it so subsequent growth
//! reclaims them without scrolling additional transcript off-screen.

use std::io;

use ratatui::backend::{Backend, ClearType, CrosstermBackend};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Size};
use ratatui::{CompletedFrame, Frame, Terminal, TerminalOptions, Viewport};

/// Tracks inline viewport height and blank rows vacated immediately above it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct InlineViewportState {
    height: u16,
    last_term_height: u16,
    vacated_above: u16,
}

/// Primary-screen `Terminal` wrapper that manages `Viewport::Inline` resizes.
pub(super) struct InlineTerminal<B: Backend = CrosstermBackend<io::Stdout>> {
    terminal: Terminal<B>,
    state: InlineViewportState,
}

impl InlineTerminal<CrosstermBackend<io::Stdout>> {
    /// Creates an inline viewport on stdout at the current cursor row.
    pub(super) fn new_stdout(height: u16, term_height: u16) -> io::Result<Self> {
        Self::new_with(CrosstermBackend::new(io::stdout()), height, term_height)
    }

    /// Resizes the stdout inline viewport when `want_height` differs from the
    /// current viewport height.
    pub(super) fn resize_stdout(&mut self, want_height: u16, term_height: u16) -> io::Result<bool> {
        self.resize_if_needed(want_height, term_height, || {
            CrosstermBackend::new(io::stdout())
        })
    }

    /// Replaces the underlying terminal after an interactive command handoff.
    pub(super) fn replace_stdout(&mut self, height: u16, term_height: u16) -> io::Result<()> {
        let clamped = height.clamp(1, term_height.max(1));
        self.terminal = create_inline_terminal_with(CrosstermBackend::new(io::stdout()), clamped)?;
        self.state = InlineViewportState {
            height: clamped,
            last_term_height: term_height,
            vacated_above: 0,
        };
        Ok(())
    }
}

impl<B: Backend> InlineTerminal<B> {
    pub(super) fn new_with(backend: B, height: u16, term_height: u16) -> io::Result<Self> {
        let clamped = height.clamp(1, term_height.max(1));
        let terminal = create_inline_terminal_with(backend, clamped)?;
        Ok(Self {
            terminal,
            state: InlineViewportState {
                height: clamped,
                last_term_height: term_height,
                vacated_above: 0,
            },
        })
    }

    pub(super) fn inner_mut(&mut self) -> &mut Terminal<B> {
        &mut self.terminal
    }

    pub(super) fn size(&self) -> io::Result<Size> {
        self.terminal.size()
    }

    pub(super) fn get_frame(&mut self) -> Frame<'_> {
        self.terminal.get_frame()
    }

    pub(super) fn draw<F>(&mut self, f: F) -> io::Result<CompletedFrame<'_>>
    where
        F: FnOnce(&mut Frame<'_>),
    {
        self.terminal.draw(f)
    }

    pub(super) fn insert_before<F>(&mut self, height: u16, draw_fn: F) -> io::Result<()>
    where
        F: FnOnce(&mut Buffer),
    {
        if height > 0 {
            self.state.vacated_above = 0;
        }
        self.terminal.insert_before(height, draw_fn)
    }

    /// Clears and recreates the inline viewport when `want_height` changes.
    ///
    /// - Shrinking a bottom-anchored viewport keeps its bottom pinned to
    ///   `term_height - 1` (zero blank rows below the status line) and records
    ///   the vacated rows above it.
    /// - Shrinking a viewport that had not reached the bottom keeps it anchored
    ///   directly below the transcript above.
    /// - Growing reclaims vacated rows above the viewport before letting
    ///   ratatui scroll the primary screen.
    pub(super) fn resize_if_needed<F>(
        &mut self,
        want_height: u16,
        term_height: u16,
        make_backend: F,
    ) -> io::Result<bool>
    where
        F: FnOnce() -> B,
    {
        if term_height != self.state.last_term_height {
            self.state.last_term_height = term_height;
            self.state.vacated_above = 0;
        }

        let term_h = term_height.max(1);
        let want_height = want_height.clamp(1, term_h);
        let old_area = self.terminal.get_frame().area();
        if want_height == self.state.height && old_area.height == want_height {
            return Ok(false);
        }

        let old_top = old_area.y;
        let old_height = old_area.height;
        let old_bottom = old_top.saturating_add(old_height);

        let (target_top, next_vacated) = if want_height < old_height {
            if old_bottom >= term_h {
                let new_top = term_h.saturating_sub(want_height);
                let shrink_by = new_top.saturating_sub(old_top);
                let vacated = self.state.vacated_above.saturating_add(shrink_by).min(new_top);
                (new_top, vacated)
            } else {
                (old_top, 0)
            }
        } else {
            let grow_by = want_height.saturating_sub(old_height);
            let reclaim = grow_by.min(self.state.vacated_above).min(old_top);
            let new_top = old_top.saturating_sub(reclaim);
            let vacated = self.state.vacated_above.saturating_sub(reclaim);
            (new_top, vacated)
        };

        // Erase the entire old viewport (and any reclaimed rows above it).
        // Clearing CurrentLine before AfterCursor ensures cell (0, clear_top)
        // is cleared across both real terminals and ratatui's TestBackend.
        let clear_top = old_top.min(target_top).min(term_h.saturating_sub(1));
        self.terminal
            .backend_mut()
            .set_cursor_position(Position::new(0, clear_top))?;
        self.terminal
            .backend_mut()
            .clear_region(ClearType::CurrentLine)?;
        self.terminal
            .backend_mut()
            .clear_region(ClearType::AfterCursor)?;

        if target_top != clear_top {
            self.terminal
                .backend_mut()
                .set_cursor_position(Position::new(0, target_top))?;
        }
        self.terminal.backend_mut().flush()?;

        self.terminal = create_inline_terminal_with(make_backend(), want_height)?;
        self.state.height = want_height;
        self.state.vacated_above = next_vacated;
        Ok(true)
    }
}

fn create_inline_terminal_with<B: Backend>(backend: B, height: u16) -> io::Result<Terminal<B>> {
    Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Inline(height),
        },
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use ratatui::backend::{TestBackend, WindowSize};
    use ratatui::buffer::Cell;
    use ratatui::layout::Rect;
    use ratatui::text::Line;
    use ratatui::widgets::{Paragraph, Widget};

    use super::*;
    use crate::ui::input::InputState;
    use crate::ui::screen::{render_inline_chrome, render_lines_into_buffer, InlinePopup};
    use crate::ui::status::StatusState;

    /// Shares a `TestBackend` across `Terminal` recreations so unit tests
    /// observe the same primary-screen buffer across inline viewport resizes.
    #[derive(Clone)]
    struct SharedBackend(Rc<RefCell<TestBackend>>);

    impl SharedBackend {
        fn new(width: u16, height: u16) -> Self {
            Self(Rc::new(RefCell::new(TestBackend::new(width, height))))
        }

        fn row_text(&self, y: u16) -> String {
            let b = self.0.borrow();
            let buf = b.buffer();
            let w = buf.area.width;
            (0..w)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        }
    }

    impl Backend for SharedBackend {
        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            self.0.borrow_mut().draw(content)
        }

        fn hide_cursor(&mut self) -> io::Result<()> {
            self.0.borrow_mut().hide_cursor()
        }

        fn show_cursor(&mut self) -> io::Result<()> {
            self.0.borrow_mut().show_cursor()
        }

        fn get_cursor_position(&mut self) -> io::Result<Position> {
            self.0.borrow_mut().get_cursor_position()
        }

        fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
            self.0.borrow_mut().set_cursor_position(position)
        }

        fn clear(&mut self) -> io::Result<()> {
            self.0.borrow_mut().clear()
        }

        fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
            self.0.borrow_mut().clear_region(clear_type)
        }

        fn append_lines(&mut self, n: u16) -> io::Result<()> {
            self.0.borrow_mut().append_lines(n)
        }

        fn size(&self) -> io::Result<Size> {
            self.0.borrow().size()
        }

        fn window_size(&mut self) -> io::Result<WindowSize> {
            self.0.borrow_mut().window_size()
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.borrow_mut().flush()
        }
    }

    fn draw_chrome(term: &mut InlineTerminal<SharedBackend>, popup_rows: usize, label: &str) {
        let input = InputState::new();
        let status = StatusState::default();
        let popup = if popup_rows == 0 {
            InlinePopup::None
        } else {
            InlinePopup::Lines(
                (0..popup_rows)
                    .map(|i| Line::from(format!("{label} row {i}")))
                    .collect(),
            )
        };
        term.draw(|f| render_inline_chrome(f, &input, &status, &popup))
            .unwrap();
    }

    fn insert_numbered(term: &mut InlineTerminal<SharedBackend>, count: u16, prefix: &str) {
        let lines: Vec<Line<'static>> = (0..count)
            .map(|i| Line::from(format!("{prefix} {i:02}")))
            .collect();
        term.insert_before(count, |buf| render_lines_into_buffer(lines, buf))
            .unwrap();
    }

    #[test]
    fn bottom_aligned_grow_shrink_grow_keeps_status_at_bottom_and_preserves_transcript() {
        let shared = SharedBackend::new(80, 24);
        let mut term = InlineTerminal::new_with(shared.clone(), 4, 24).unwrap();
        insert_numbered(&mut term, 20, "tx");
        draw_chrome(&mut term, 0, "");
        assert_eq!(term.get_frame().area(), Rect::new(0, 20, 80, 4));
        assert!(shared.row_text(23).starts_with("idle · no agent"));

        // Grow for a 9-row popup (viewport 4 -> 13).
        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "MENU");
        assert_eq!(term.get_frame().area(), Rect::new(0, 11, 80, 13));
        assert_eq!(shared.row_text(0), "tx 09");
        assert_eq!(shared.row_text(10), "tx 19");
        assert_eq!(shared.row_text(11), "MENU row 0");
        assert!(shared.row_text(23).starts_with("idle · no agent"));

        // Shrink back to 4: status stays at row 23, rows 11..19 cleared, transcript intact.
        assert!(term.resize_if_needed(4, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 0, "");
        assert_eq!(term.get_frame().area(), Rect::new(0, 20, 80, 4));
        assert_eq!(shared.row_text(0), "tx 09");
        assert_eq!(shared.row_text(10), "tx 19");
        for y in 11..20 {
            assert_eq!(shared.row_text(y), "", "ghost artifact on row {y}");
        }
        assert!(shared.row_text(20).starts_with("────"));
        assert!(shared.row_text(21).starts_with(">"));
        assert!(shared.row_text(22).starts_with("────"));
        assert!(shared.row_text(23).starts_with("idle · no agent"));

        // Grow again to 13: reclaims vacated rows without scrolling transcript further.
        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "MENU2");
        assert_eq!(term.get_frame().area(), Rect::new(0, 11, 80, 13));
        assert_eq!(shared.row_text(0), "tx 09");
        assert_eq!(shared.row_text(10), "tx 19");
        assert_eq!(shared.row_text(11), "MENU2 row 0");

        // Shrink again to 4: cleanly returns to bottom.
        assert!(term.resize_if_needed(4, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 0, "");
        assert_eq!(term.get_frame().area(), Rect::new(0, 20, 80, 4));
        for y in 11..20 {
            assert_eq!(shared.row_text(y), "", "ghost artifact on row {y}");
        }
        assert!(shared.row_text(23).starts_with("idle · no agent"));
    }

    #[test]
    fn partial_shrink_and_regrow_stays_bottom_aligned() {
        let shared = SharedBackend::new(80, 24);
        let mut term = InlineTerminal::new_with(shared.clone(), 4, 24).unwrap();
        insert_numbered(&mut term, 20, "tx");
        draw_chrome(&mut term, 0, "");

        // 4 -> 13 -> 7 -> 13 -> 4
        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "FULL");
        assert_eq!(term.get_frame().area(), Rect::new(0, 11, 80, 13));

        assert!(term.resize_if_needed(7, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 3, "FILT");
        assert_eq!(term.get_frame().area(), Rect::new(0, 17, 80, 7));
        for y in 11..17 {
            assert_eq!(shared.row_text(y), "", "ghost artifact on row {y}");
        }
        assert_eq!(shared.row_text(17), "FILT row 0");
        assert!(shared.row_text(23).starts_with("idle · no agent"));

        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "FULL2");
        assert_eq!(term.get_frame().area(), Rect::new(0, 11, 80, 13));
        assert_eq!(shared.row_text(10), "tx 19");

        assert!(term.resize_if_needed(4, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 0, "");
        assert_eq!(term.get_frame().area(), Rect::new(0, 20, 80, 4));
        assert!(shared.row_text(23).starts_with("idle · no agent"));
    }

    #[test]
    fn diff_panel_grow_and_shrink_bottom_aligns_at_80x24_and_120x30() {
        for (w, h) in [(80u16, 24u16), (120u16, 30u16)] {
            let shared = SharedBackend::new(w, h);
            let mut term = InlineTerminal::new_with(shared.clone(), 4, h).unwrap();
            insert_numbered(&mut term, 4, "welcome");
            draw_chrome(&mut term, 0, "");

            // Diff panel takes h - 2 rows, scrolling the viewport to the bottom.
            let diff_h = h - 2;
            assert!(term.resize_if_needed(diff_h, h, || shared.clone()).unwrap());
            draw_chrome(&mut term, (diff_h - 4) as usize, "DIFF");
            assert_eq!(term.get_frame().area(), Rect::new(0, 2, w, diff_h));

            // Closing the diff panel returns chrome to the bottom 4 rows with no ghosts.
            assert!(term.resize_if_needed(4, h, || shared.clone()).unwrap());
            draw_chrome(&mut term, 0, "");
            let top = h - 4;
            assert_eq!(term.get_frame().area(), Rect::new(0, top, w, 4));
            for y in 2..top {
                assert_eq!(shared.row_text(y), "", "ghost diff row {y} at {w}x{h}");
            }
            assert!(shared.row_text(h - 1).starts_with("idle · no agent"));
        }
    }

    #[test]
    fn non_bottom_anchored_grow_and_shrink_returns_directly_below_transcript() {
        let shared = SharedBackend::new(80, 24);
        let mut term = InlineTerminal::new_with(shared.clone(), 4, 24).unwrap();
        insert_numbered(&mut term, 4, "welcome");
        draw_chrome(&mut term, 0, "");
        assert_eq!(term.get_frame().area(), Rect::new(0, 4, 80, 4));

        // Opening a 9-row menu fits without hitting row 23 (4 + 13 = 17 < 24).
        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "MENU");
        assert_eq!(term.get_frame().area(), Rect::new(0, 4, 80, 13));

        // Closing returns directly below welcome with zero ghost rows below.
        assert!(term.resize_if_needed(4, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 0, "");
        assert_eq!(term.get_frame().area(), Rect::new(0, 4, 80, 4));
        assert_eq!(shared.row_text(0), "welcome 00");
        assert_eq!(shared.row_text(3), "welcome 03");
        assert!(shared.row_text(7).starts_with("idle · no agent"));
        for y in 8..24 {
            assert_eq!(shared.row_text(y), "", "ghost menu row {y}");
        }
    }

    #[test]
    fn insert_after_shrink_does_not_get_overwritten_by_next_grow() {
        let shared = SharedBackend::new(80, 24);
        let mut term = InlineTerminal::new_with(shared.clone(), 4, 24).unwrap();
        insert_numbered(&mut term, 20, "tx");
        draw_chrome(&mut term, 0, "");

        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "MENU");
        assert!(term.resize_if_needed(4, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 0, "");

        // New transcript output arrives above the shrunken viewport.
        term.insert_before(2, |buf| {
            Paragraph::new(vec![Line::from("NEW_A"), Line::from("NEW_B")]).render(buf.area, buf);
        })
        .unwrap();

        // Next grow must scroll rather than overwrite NEW_A / NEW_B.
        assert!(term.resize_if_needed(13, 24, || shared.clone()).unwrap());
        draw_chrome(&mut term, 9, "MENU2");
        assert_eq!(shared.row_text(9), "NEW_A");
        assert_eq!(shared.row_text(10), "NEW_B");
    }
}
