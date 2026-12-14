//! Primary-screen bottom-pinned viewport, downward transcript flow, real
//! terminal scrollback via `DECSTBM`, zero-gap popup shrink repaint, and
//! clean resize reflow (`CSI 2J` + `CSI 3J`).
//!
//! From startup, the input chrome sits pinned on the bottom `height` rows of
//! the terminal (`scroll_rows..term_h`, where `scroll_rows = term_h - height`).
//! Transcript lines print starting at row 0 and flow strictly downward through
//! `0..scroll_rows`. Scrolling inside `DECSTBM(1, scroll_rows)` (top margin 1)
//! pushes evicted rows into real terminal scrollback while keeping the bottom
//! chrome pinned. Opening/closing a popup overlays and repaints from `history`
//! without pushing duplicate lines to scrollback or leaving a blank band.

use std::io::{self, Write};

use ratatui::backend::{Backend, ClearType, CrosstermBackend};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;
use ratatui::{CompletedFrame, Frame, Terminal, TerminalOptions, Viewport};

mod scroll;
use scroll::Reading;

use super::input_wrap::display_width;
use super::screen::{prepare_transcript_lines, render_lines_into_buffer};

/// Scroll-region and scrollback-clear primitives so stdout and `TestBackend`
/// share identical downward-flow, shrink-repaint, and resize-reflow logic.
pub(super) trait ScrollRegionBackend: Backend {
    fn scroll_top_region_up(&mut self, scroll_rows: u16, count: u16) -> io::Result<()>;
    fn clear_screen_and_scrollback(&mut self) -> io::Result<()>;
}

impl ScrollRegionBackend for CrosstermBackend<io::Stdout> {
    fn scroll_top_region_up(&mut self, scroll_rows: u16, count: u16) -> io::Result<()> {
        if scroll_rows == 0 || count == 0 {
            return Ok(());
        }
        Backend::flush(self)?;
        let mut out = io::stdout();
        // Reset SGR before scrolling so new blank lines inherit default attributes.
        write!(out, "\x1b[0m\x1b[1;{scroll_rows}r\x1b[{scroll_rows};1H")?;
        for _ in 0..count {
            out.write_all(b"\r\n")?;
        }
        out.write_all(b"\x1b[r")?;
        out.flush()
    }

    fn clear_screen_and_scrollback(&mut self) -> io::Result<()> {
        Backend::flush(self)?;
        let mut out = io::stdout();
        // Reset SGR, clear visible screen (2J), clear scrollback (3J), home cursor (H).
        out.write_all(b"\x1b[0m\x1b[2J\x1b[3J\x1b[H")?;
        out.flush()
    }
}

/// Base idle footer height (top rule + 1 input row + bottom rule + status).
const BASE_FOOTER_HEIGHT: u16 = 4;

/// Tracks the pinned bottom chrome height, terminal size, visible transcript
/// window, and how many wrapped rows are already in terminal scrollback.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct PinnedViewportState {
    height: u16,
    term_w: u16,
    term_h: u16,
    content_rows: u16,
    /// Wrapped transcript rows at `term_w` already pushed into scrollback.
    pushed_rows: usize,
    /// Wrapped index currently rendered at screen row 0.
    screen_top: usize,
}

impl PinnedViewportState {
    fn scroll_rows(self) -> u16 {
        self.term_h.saturating_sub(self.height)
    }

    fn base_scroll_rows(self) -> u16 {
        self.term_h.saturating_sub(BASE_FOOTER_HEIGHT.min(self.term_h))
    }
}

/// Primary-screen `Terminal` wrapper with a bottom-pinned `Viewport::Fixed`
/// chrome area and downward-flowing transcript above it.
pub(super) struct InlineTerminal<B: ScrollRegionBackend = CrosstermBackend<io::Stdout>> {
    terminal: Terminal<B>,
    state: PinnedViewportState,
    reading: Option<Reading>,
    mouse_captured: bool,
}

impl InlineTerminal<CrosstermBackend<io::Stdout>> {
    pub(super) fn new_stdout(height: u16, term_width: u16, term_height: u16) -> io::Result<Self> {
        Self::new_with(CrosstermBackend::new(io::stdout()), height, term_width, term_height)
    }

    pub(super) fn capture_mouse(&mut self, enable: bool) -> io::Result<()> {
        if enable != self.mouse_captured {
            if enable {
                crossterm::execute!(io::stdout(), crossterm::event::EnableMouseCapture)?;
            } else {
                crossterm::execute!(io::stdout(), crossterm::event::DisableMouseCapture)?;
            }
            self.mouse_captured = enable;
        }
        Ok(())
    }

    pub(super) fn resize_stdout(
        &mut self,
        want_height: u16,
        term_height: u16,
        history: &[Line<'static>],
    ) -> io::Result<bool> {
        self.resize_if_needed(want_height, term_height, history, || {
            CrosstermBackend::new(io::stdout())
        })
    }

    pub(super) fn reflow_stdout(
        &mut self,
        new_w: u16,
        new_h: u16,
        want_height: u16,
        history: &[Line<'static>],
    ) -> io::Result<()> {
        self.reflow_on_resize(new_w, new_h, want_height, history, || {
            CrosstermBackend::new(io::stdout())
        })
    }

    /// Restores the bottom-pinned viewport after an interactive command handoff
    /// without erasing output printed above the cursor.
    pub(super) fn replace_stdout(
        &mut self,
        height: u16,
        term_width: u16,
        term_height: u16,
    ) -> io::Result<()> {
        let term_h = term_height.max(1);
        let term_w = term_width.max(1);
        let clamped = height.clamp(1, term_h);
        let scroll_rows = term_h.saturating_sub(clamped);
        let cur_y = crossterm::cursor::position().map(|(_, y)| y).unwrap_or(0);
        let mut backend = CrosstermBackend::new(io::stdout());
        let content_rows = if cur_y > scroll_rows && scroll_rows > 0 {
            let overflow = cur_y.saturating_sub(scroll_rows);
            backend.scroll_top_region_up(term_h, overflow)?;
            scroll_rows
        } else {
            cur_y.min(scroll_rows)
        };
        let area = Rect::new(0, scroll_rows, term_w, clamped);
        clear_from_row(&mut backend, scroll_rows, term_h)?;
        backend.set_cursor_position(Position::new(0, scroll_rows))?;
        Backend::flush(&mut backend)?;
        self.terminal = create_fixed_terminal_with(backend, area)?;
        self.state = PinnedViewportState {
            height: clamped,
            term_w,
            term_h,
            content_rows,
            pushed_rows: self.state.pushed_rows,
            screen_top: self.state.pushed_rows,
        };
        Ok(())
    }
}

impl<B: ScrollRegionBackend> InlineTerminal<B> {
    pub(super) fn new_with(
        mut backend: B,
        height: u16,
        term_width: u16,
        term_height: u16,
    ) -> io::Result<Self> {
        let term_h = term_height.max(1);
        let term_w = term_width.max(1);
        let clamped = height.clamp(1, term_h);
        let scroll_rows = term_h.saturating_sub(clamped);
        let area = Rect::new(0, scroll_rows, term_w, clamped);
        backend.set_cursor_position(Position::new(0, 0))?;
        backend.clear_region(ClearType::All)?;
        backend.set_cursor_position(Position::new(0, scroll_rows))?;
        Backend::flush(&mut backend)?;
        let terminal = create_fixed_terminal_with(backend, area)?;
        Ok(Self {
            terminal,
            reading: None,
            mouse_captured: false,
            state: PinnedViewportState {
                height: clamped,
                term_w,
                term_h,
                content_rows: 0,
                pushed_rows: 0,
                screen_top: 0,
            },
        })
    }

    pub(super) fn inner_mut(&mut self) -> &mut Terminal<B> {
        &mut self.terminal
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

    /// Appends `new_lines` (already added to `history`) flowing downward above
    /// the pinned footer. When idle (`scroll_rows == base_scroll`), uses the
    /// fast incremental scroll path; when a popup/working bar shrinks the
    /// visible region, pushes only lines past `base_scroll` into scrollback
    /// and redraws the visible tail so closing the popup leaves zero blank gap
    /// and zero scrollback duplication.
    pub(super) fn append_transcript(
        &mut self,
        new_lines: &[Line<'static>],
        history: &[Line<'static>],
    ) -> io::Result<()> {
        let scroll_rows = self.state.scroll_rows();
        if self.reading.is_some() || new_lines.is_empty() || scroll_rows == 0 {
            return Ok(());
        }
        let w = self.state.term_w.max(1);
        let base_scroll = self.state.base_scroll_rows();

        if scroll_rows == base_scroll && self.state.screen_top == self.state.pushed_rows {
            let added = prepare_transcript_lines(new_lines, w);
            let h = added.len().min(u16::MAX as usize) as u16;
            if h == 0 {
                return Ok(());
            }
            let mut full = Buffer::empty(Rect::new(0, 0, w, h));
            render_lines_into_buffer(added, &mut full);
            let free = scroll_rows.saturating_sub(self.state.content_rows);
            let direct = h.min(free);
            if direct > 0 {
                let dst_y = self.state.content_rows;
                draw_buffer_slice(self.terminal.backend_mut(), &full, 0, direct, dst_y)?;
                self.state.content_rows = self.state.content_rows.saturating_add(direct);
            }
            for row_idx in direct..h {
                self.terminal
                    .backend_mut()
                    .scroll_top_region_up(scroll_rows, 1)?;
                self.state.pushed_rows += 1;
                self.state.screen_top += 1;
                draw_buffer_slice(
                    self.terminal.backend_mut(),
                    &full,
                    row_idx,
                    1,
                    scroll_rows - 1,
                )?;
            }
            self.terminal
                .backend_mut()
                .set_cursor_position(Position::new(0, scroll_rows))?;
            return self.terminal.backend_mut().flush();
        }

        let wrapped = prepare_transcript_lines(history, w);
        let want_sb = wrapped.len().saturating_sub(usize::from(base_scroll));
        if want_sb > self.state.pushed_rows {
            let delta = &wrapped[self.state.pushed_rows..want_sb];
            push_rows_to_scrollback(self.terminal.backend_mut(), w, scroll_rows, delta)?;
            self.state.pushed_rows = want_sb;
        }
        self.repaint_visible_slice(&wrapped, scroll_rows)?;
        self.terminal
            .backend_mut()
            .set_cursor_position(Position::new(0, scroll_rows))?;
        self.terminal.backend_mut().flush()
    }

    /// Resizes the bottom-pinned viewport when `want_height` changes (popup
    /// open/close, permission box, working line, wrapped input growth/shrink).
    /// Never pushes duplicate rows to scrollback; repaints the visible tail of
    /// `history` into `0..new_scroll` so shrinking leaves zero blank gap.
    pub(super) fn resize_if_needed<F>(
        &mut self,
        want_height: u16,
        term_height: u16,
        history: &[Line<'static>],
        make_backend: F,
    ) -> io::Result<bool>
    where
        F: FnOnce() -> B,
    {
        let term_h = term_height.max(1);
        let want = want_height.clamp(1, term_h);
        let new_scroll = term_h.saturating_sub(want);
        let old_area = self.terminal.get_frame().area();
        if want == self.state.height
            && term_h == self.state.term_h
            && old_area.height == want
            && old_area.y == new_scroll
        {
            return Ok(false);
        }

        let old_scroll = self.state.scroll_rows();
        let clear_top = old_scroll.min(new_scroll).min(term_h.saturating_sub(1));
        clear_from_row(self.terminal.backend_mut(), clear_top, term_h)?;

        if new_scroll > 0 {
            let w = self.state.term_w.max(1);
            let wrapped = prepare_transcript_lines(history, w);
            self.repaint_visible_slice(&wrapped, new_scroll)?;
        } else {
            self.state.content_rows = 0;
        }

        let area = Rect::new(0, new_scroll, self.state.term_w, want);
        self.terminal
            .backend_mut()
            .set_cursor_position(Position::new(0, new_scroll))?;
        self.terminal.backend_mut().flush()?;

        self.terminal = create_fixed_terminal_with(make_backend(), area)?;
        self.state.height = want;
        self.state.term_h = term_h;
        Ok(true)
    }

    /// Handles a terminal dimension change (`new_w`, `new_h`): emits
    /// `CSI 2J + CSI 3J + H` to clear both the visible screen and scrollback,
    /// reprints the transcript once at `new_w` (pushing overflow cleanly into
    /// scrollback with zero duplicates and zero leftover rules), and pins the
    /// bottom chrome at `new_h - want_height .. new_h`.
    pub(super) fn reflow_on_resize<F>(
        &mut self,
        new_w: u16,
        new_h: u16,
        want_height: u16,
        history: &[Line<'static>],
        make_backend: F,
    ) -> io::Result<()>
    where
        F: FnOnce() -> B,
    {
        let w = new_w.max(1);
        let h = new_h.max(1);
        let want = want_height.clamp(1, h);
        let scroll_rows = h.saturating_sub(want);
        let base_scroll = h.saturating_sub(BASE_FOOTER_HEIGHT.min(h)) as usize;

        let wrapped = prepare_transcript_lines(history, w);
        let push_count = wrapped.len().saturating_sub(base_scroll);

        let backend = self.terminal.backend_mut();
        backend.clear_screen_and_scrollback()?;

        if push_count > 0 && scroll_rows > 0 {
            push_rows_to_scrollback(backend, w, scroll_rows, &wrapped[..push_count])?;
            clear_rows(backend, 0, scroll_rows)?;
        }

        let end = wrapped.len().saturating_sub(usize::from(scroll_rows));
        let visible_start = self.reading.as_mut().map_or(end, |view| {
            view.reflow(history, w);
            view.top.min(end)
        });
        let shown = &wrapped[visible_start..(visible_start + usize::from(scroll_rows)).min(wrapped.len())];
        let content_rows = shown.len() as u16;
        if content_rows > 0 {
            let mut buf = Buffer::empty(Rect::new(0, 0, w, content_rows));
            render_lines_into_buffer(shown.to_vec(), &mut buf);
            draw_buffer_slice(backend, &buf, 0, content_rows, 0)?;
        }

        let area = Rect::new(0, scroll_rows, w, want);
        backend.set_cursor_position(Position::new(0, scroll_rows))?;
        Backend::flush(backend)?;

        self.terminal = create_fixed_terminal_with(make_backend(), area)?;
        self.state = PinnedViewportState {
            height: want,
            term_w: w,
            term_h: h,
            content_rows,
            pushed_rows: push_count,
            screen_top: visible_start,
        };
        Ok(())
    }

    fn repaint_visible_slice(
        &mut self,
        wrapped: &[Line<'static>],
        scroll_rows: u16,
    ) -> io::Result<()> {
        let w = self.state.term_w.max(1);
        let avail = usize::from(scroll_rows);
        let end = wrapped.len().saturating_sub(avail);
        let start = self.reading.as_ref().map_or(end, |r| r.top.min(end));
        let shown = &wrapped[start..(start + avail).min(wrapped.len())];
        let rows = shown.len() as u16;
        let backend = self.terminal.backend_mut();
        if rows > 0 {
            let mut buf = Buffer::empty(Rect::new(0, 0, w, rows));
            render_lines_into_buffer(shown.to_vec(), &mut buf);
            draw_buffer_slice(backend, &buf, 0, rows, 0)?;
        }
        if rows < scroll_rows {
            clear_rows(backend, rows, scroll_rows)?;
        }
        self.state.screen_top = start;
        self.state.content_rows = rows;
        Ok(())
    }
}

/// Pushes `lines` in exact order into real terminal scrollback using
/// `DECSTBM(1, scroll_rows)` in chunks of at most `scroll_rows`.
fn push_rows_to_scrollback<B: ScrollRegionBackend>(
    backend: &mut B,
    width: u16,
    scroll_rows: u16,
    lines: &[Line<'static>],
) -> io::Result<()> {
    if scroll_rows == 0 || lines.is_empty() {
        return Ok(());
    }
    let chunk_size = usize::from(scroll_rows);
    for chunk in lines.chunks(chunk_size) {
        let k = chunk.len() as u16;
        let mut buf = Buffer::empty(Rect::new(0, 0, width, k));
        render_lines_into_buffer(chunk.to_vec(), &mut buf);
        draw_buffer_slice(backend, &buf, 0, k, 0)?;
        backend.scroll_top_region_up(scroll_rows, k)?;
    }
    Ok(())
}

fn clear_rows<B: Backend>(backend: &mut B, start_row: u16, end_row: u16) -> io::Result<()> {
    for y in start_row..end_row {
        backend.set_cursor_position(Position::new(0, y))?;
        backend.clear_region(ClearType::CurrentLine)?;
    }
    Ok(())
}

fn clear_from_row<B: Backend>(backend: &mut B, start_row: u16, term_h: u16) -> io::Result<()> {
    let row = start_row.min(term_h.saturating_sub(1));
    backend.set_cursor_position(Position::new(0, row))?;
    backend.clear_region(ClearType::CurrentLine)?;
    backend.clear_region(ClearType::AfterCursor)
}

fn draw_buffer_slice<B: Backend>(
    backend: &mut B,
    buf: &Buffer,
    src_y: u16,
    rows: u16,
    dst_y: u16,
) -> io::Result<()> {
    let w = buf.area.width;
    let mut cells: Vec<(u16, u16, &Cell)> = Vec::with_capacity(usize::from(w) * usize::from(rows));
    for dy in 0..rows {
        let sy = src_y + dy;
        let ty = dst_y + dy;
        let mut to_skip = 0usize;
        for x in 0..w {
            if to_skip > 0 {
                to_skip -= 1;
                continue;
            }
            let cell = &buf[(x, sy)];
            to_skip = display_width(cell.symbol()).saturating_sub(1);
            cells.push((x, ty, cell));
        }
    }
    backend.draw(cells.into_iter())
}

fn create_fixed_terminal_with<B: Backend>(backend: B, area: Rect) -> io::Result<Terminal<B>> {
    Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(area),
        },
    )
}
