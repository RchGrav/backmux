//! Scroll the interface transcript independently of the pane recording.

use super::*;
use crossterm::event::{Event, KeyCode, KeyEventKind, MouseEventKind};

pub(super) struct Reading {
    pub(super) top: usize,
    rows: Vec<Line<'static>>,
    width: u16,
    count: usize,
}

impl Reading {
    /// Preserve the source line across width changes. Wrapped row numbers
    /// alone refer to different text after resizing a split.
    pub(super) fn reflow(&mut self, history: &[Line<'static>], width: u16) {
        if self.width == width { return; }
        let mut old = 0;
        let mut new = 0;
        for line in history {
            let one = std::slice::from_ref(line);
            let before = prepare_transcript_lines(one, self.width).len();
            let after = prepare_transcript_lines(one, width).len();
            if old + before > self.top {
                self.top = new + (self.top - old).min(after.saturating_sub(1));
                break;
            }
            old += before;
            new += after;
        }
        self.width = width;
        self.rows.clear();
        self.count = 0;
    }
}

impl<B: ScrollRegionBackend> InlineTerminal<B> {
    pub(in crate::ui) fn show_help(
        &mut self,
        history: &[Line<'static>],
        first: usize,
    ) -> io::Result<()> {
        let width = self.state.term_w;
        let height = self.state.base_scroll_rows() as usize;
        let help = prepare_transcript_lines(&history[first..], width);
        if help.len() <= height {
            return self.append_transcript(&history[first..], history);
        }
        // Avoid scrolling a long reference through the terminal one row at a time.
        let mut rows = prepare_transcript_lines(&history[..first], width);
        let top = rows.len();
        rows.extend(help);
        self.reading = Some(Reading { top, rows: Vec::new(), width, count: history.len() });
        self.repaint_visible_slice(&rows, self.state.scroll_rows())?;
        self.reading.as_mut().unwrap().rows = rows;
        self.terminal.backend_mut().flush()
    }

    pub(in crate::ui) fn reading_hint(&self) -> Option<String> {
        self.reading.as_ref().map(|_| "Scrollback · End or Esc to return".into())
    }

    pub(in crate::ui) fn scroll_event(
        &mut self,
        event: &Event,
        history: &[Line<'static>],
    ) -> io::Result<bool> {
        let height = self.state.scroll_rows();
        let page = height.max(2) as isize - 1;
        let reading = self.reading.is_some();
        let (step, consume) = match event {
            Event::Mouse(m) => match m.kind {
                MouseEventKind::ScrollUp => (-3, true),
                MouseEventKind::ScrollDown if reading => (3, true),
                _ => return Ok(false),
            },
            Event::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::PageUp => (-page, true),
                _ if !reading => return Ok(false),
                KeyCode::PageDown => (page, true),
                KeyCode::Up => (-1, true),
                KeyCode::Down => (1, true),
                KeyCode::Home => (isize::MIN, true),
                KeyCode::End | KeyCode::Esc => (isize::MAX, true),
                _ => (isize::MAX, false),
            },
            Event::Paste(_) if reading => (isize::MAX, false),
            _ => return Ok(false),
        };
        let width = self.state.term_w;
        let mut view = self.reading.take().unwrap_or_else(|| Reading {
            top: self.state.screen_top,
            rows: Vec::new(),
            width,
            count: 0,
        });
        if width != view.width || history.len() < view.count {
            view.rows.clear();
            view.count = 0;
            view.width = width;
        }
        view.rows.extend(prepare_transcript_lines(&history[view.count..], width));
        view.count = history.len();
        let end = view.rows.len().saturating_sub(height as usize);
        view.top = view.top.min(end).saturating_add_signed(step).min(end);
        let rows = std::mem::take(&mut view.rows);
        if view.top < end {
            self.reading = Some(view);
        }
        self.repaint_visible_slice(&rows, height)?;
        if let Some(view) = &mut self.reading {
            view.rows = rows;
        } else {
            self.state.pushed_rows = rows.len().saturating_sub(self.state.base_scroll_rows() as usize);
        }
        self.terminal.backend_mut().flush()?;
        Ok(consume)
    }
}
