//! Unit tests for bottom-pinned `InlineTerminal`, downward transcript flow,
//! `DECSTBM` scrollback preservation, zero-gap shrink repaint (U4), and
//! zero-duplication resize reflow (U3).

use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use ratatui::backend::{Backend, ClearType, TestBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Rect, Size};
use ratatui::text::Line;

use super::input::InputState;
use super::screen::{render_inline_chrome, ChromeView, InlinePopup};
use super::status::StatusState;
use super::viewport::{InlineTerminal, ScrollRegionBackend};

struct MockTerminalState {
    backend: TestBackend,
    scrollback: Vec<String>,
}

/// Shares a `TestBackend` and simulated real scrollback buffer across
/// `Terminal` recreations.
#[derive(Clone)]
struct SharedBackend(Rc<RefCell<MockTerminalState>>);

impl SharedBackend {
    fn new(width: u16, height: u16) -> Self {
        Self(Rc::new(RefCell::new(MockTerminalState {
            backend: TestBackend::new(width, height),
            scrollback: Vec::new(),
        })))
    }

    fn resize(&self, width: u16, height: u16) {
        self.0.borrow_mut().backend.resize(width, height);
    }

    fn row_text(&self, y: u16) -> String {
        let s = self.0.borrow();
        let buf = s.backend.buffer();
        let w = buf.area.width;
        (0..w)
            .map(|x| buf[(x, y)].symbol())
            .collect::<String>()
            .trim_end()
            .to_string()
    }

    fn scrollback(&self) -> Vec<String> {
        self.0.borrow().scrollback.clone()
    }

    fn all_transcript_lines(&self, scroll_rows: u16) -> Vec<String> {
        let mut out = self.scrollback();
        for y in 0..scroll_rows {
            out.push(self.row_text(y));
        }
        out
    }
}

impl Backend for SharedBackend {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        self.0.borrow_mut().backend.draw(content)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.0.borrow_mut().backend.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.0.borrow_mut().backend.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.0.borrow_mut().backend.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.0.borrow_mut().backend.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.0.borrow_mut().backend.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.0.borrow_mut().backend.clear_region(clear_type)
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.0.borrow_mut().backend.append_lines(n)
    }

    fn size(&self) -> io::Result<Size> {
        self.0.borrow().backend.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.0.borrow_mut().backend.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.borrow_mut().backend.flush()
    }
}

impl ScrollRegionBackend for SharedBackend {
    fn scroll_top_region_up(&mut self, scroll_rows: u16, count: u16) -> io::Result<()> {
        let mut s = self.0.borrow_mut();
        let w = s.backend.buffer().area.width;
        let h = scroll_rows.min(s.backend.buffer().area.height);
        for _ in 0..count {
            if h == 0 {
                break;
            }
            let top: String = (0..w)
                .map(|x| s.backend.buffer()[(x, 0)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string();
            s.scrollback.push(top);
            let mut shifted: Vec<(u16, u16, Cell)> = Vec::new();
            for y in 0..h.saturating_sub(1) {
                for x in 0..w {
                    shifted.push((x, y, s.backend.buffer()[(x, y + 1)].clone()));
                }
            }
            let blank = Cell::default();
            for x in 0..w {
                shifted.push((x, h - 1, blank.clone()));
            }
            s.backend
                .draw(shifted.iter().map(|(x, y, c)| (*x, *y, c)))?;
        }
        Ok(())
    }

    fn clear_screen_and_scrollback(&mut self) -> io::Result<()> {
        let mut s = self.0.borrow_mut();
        s.scrollback.clear();
        s.backend.clear_region(ClearType::All)?;
        s.backend.set_cursor_position(Position::new(0, 0))
    }
}

fn draw_chrome(term: &mut InlineTerminal<SharedBackend>, popup_rows: usize, label: &str, h: u16) {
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
    let chrome = ChromeView {
        input: &input,
        status: &status,
        popup: &popup,
        working: None,
        term_height: h,
    };
    term.draw(|f| render_inline_chrome(f, &chrome)).unwrap();
}

fn push_numbered(
    term: &mut InlineTerminal<SharedBackend>,
    history: &mut Vec<Line<'static>>,
    count: u16,
    prefix: &str,
) {
    let new_lines: Vec<Line<'static>> = (0..count)
        .map(|i| Line::from(format!("{prefix} {i:02}")))
        .collect();
    history.extend(new_lines.iter().cloned());
    term.append_transcript(&new_lines, history).unwrap();
}

#[test]
fn startup_pins_footer_to_bottom_and_transcript_flows_downward_from_row_zero() {
    let shared = SharedBackend::new(80, 24);
    let mut term = InlineTerminal::new_with(shared.clone(), 4, 80, 24).unwrap();
    let mut history = Vec::new();
    push_numbered(&mut term, &mut history, 4, "welcome");
    draw_chrome(&mut term, 0, "", 24);

    assert_eq!(term.get_frame().area(), Rect::new(0, 20, 80, 4));
    assert_eq!(shared.row_text(0), " welcome 00");
    assert_eq!(shared.row_text(3), " welcome 03");
    for y in 4..20 {
        assert_eq!(shared.row_text(y), "", "unexpected content on row {y}");
    }
    assert!(shared.row_text(20).starts_with("────"));
    assert!(shared.row_text(23).starts_with("idle · no agent"));
    assert!(shared.scrollback().is_empty());
}

#[test]
fn popup_shrink_repaints_transcript_with_zero_blank_gap_and_zero_scrollback_duplication() {
    let shared = SharedBackend::new(80, 24);
    let mut term = InlineTerminal::new_with(shared.clone(), 4, 80, 24).unwrap();
    let mut history = Vec::new();
    push_numbered(&mut term, &mut history, 25, "tx");
    draw_chrome(&mut term, 0, "", 24);

    assert_eq!(shared.scrollback(), [" tx 00", " tx 01", " tx 02", " tx 03", " tx 04"]);
    assert_eq!(shared.row_text(0), " tx 05");
    assert_eq!(shared.row_text(19), " tx 24");

    // Grow for 9-row permission box/menu: overlays rows 11..20, shows latest tx above it,
    // does NOT push duplicate rows into scrollback.
    assert!(term.resize_if_needed(13, 24, &history, || shared.clone()).unwrap());
    draw_chrome(&mut term, 9, "PERM", 24);
    assert_eq!(shared.scrollback().len(), 5);
    assert_eq!(shared.row_text(0), " tx 14");
    assert_eq!(shared.row_text(10), " tx 24");

    // Shrink back to 4: repaints tx 05..tx 24 across rows 0..20 with ZERO blank gap!
    assert!(term.resize_if_needed(4, 24, &history, || shared.clone()).unwrap());
    draw_chrome(&mut term, 0, "", 24);
    assert_eq!(term.get_frame().area(), Rect::new(0, 20, 80, 4));
    assert_eq!(shared.row_text(0), " tx 05");
    assert_eq!(shared.row_text(19), " tx 24");
    assert!(shared.row_text(20).starts_with("────"));
    assert_eq!(shared.scrollback(), [" tx 00", " tx 01", " tx 02", " tx 03", " tx 04"]);

    // Subsequent lines continue seamlessly without duplicating any scrollback row.
    let more = vec![Line::from("NEW_A"), Line::from("NEW_B")];
    history.extend(more.iter().cloned());
    term.append_transcript(&more, &history).unwrap();
    assert_eq!(shared.row_text(17), " tx 24");
    assert_eq!(shared.row_text(18), " NEW_A");
    assert_eq!(shared.row_text(19), " NEW_B");
    assert_eq!(
        shared.scrollback(),
        [" tx 00", " tx 01", " tx 02", " tx 03", " tx 04", " tx 05", " tx 06"]
    );
}

#[test]
fn reflow_on_resize_reprints_once_with_zero_scrollback_duplication_and_no_old_rules() {
    let shared = SharedBackend::new(80, 24);
    let mut term = InlineTerminal::new_with(shared.clone(), 4, 80, 24).unwrap();
    let mut history: Vec<Line<'static>> = (1..=40)
        .map(|i| Line::from(format!("- Detail line {i:03}: the answer keeps going so the transcript must scroll.")))
        .chain([Line::from(""), Line::from("That is everything.")])
        .collect();
    term.append_transcript(&history.clone(), &history).unwrap();
    draw_chrome(&mut term, 0, "", 24);

    // Resize 80x24 -> 60x20 -> 100x30.
    shared.resize(60, 20);
    term.reflow_on_resize(60, 20, 4, &history, || shared.clone())
        .unwrap();
    draw_chrome(&mut term, 0, "", 20);
    assert_eq!(term.get_frame().area(), Rect::new(0, 16, 60, 4));
    assert_eq!(shared.row_text(15), " That is everything.");

    shared.resize(100, 30);
    term.reflow_on_resize(100, 30, 4, &history, || shared.clone())
        .unwrap();
    draw_chrome(&mut term, 0, "", 30);
    assert_eq!(term.get_frame().area(), Rect::new(0, 26, 100, 4));
    assert_eq!(shared.row_text(25), "  That is everything.");
    assert!(shared.row_text(29).starts_with("idle · no agent"));

    // Scrollback + visible transcript contains EVERY line exactly ONCE and zero footer rules!
    let all = shared.all_transcript_lines(26);
    assert_eq!(all.iter().filter(|l| l.contains("Detail line 001")).count(), 1, "{all:?}");
    assert_eq!(all.iter().filter(|l| l.contains("Detail line 040")).count(), 1, "{all:?}");
    assert_eq!(all.iter().filter(|l| *l == "  That is everything.").count(), 1, "{all:?}");
    assert!(!all.iter().any(|l| l.starts_with("────")), "old rule in scrollback: {all:?}");
    assert!(!all.iter().any(|l| l == ">"), "old prompt in scrollback: {all:?}");

    // Follow-up line appends cleanly after resize.
    let tail = vec![Line::from("AFTER_RESIZE")];
    history.extend(tail.iter().cloned());
    term.append_transcript(&tail, &history).unwrap();
    assert_eq!(shared.row_text(25), "  AFTER_RESIZE");
}

#[test]
fn scrollback_keeps_its_place_through_output_and_resize_then_returns_to_live_text() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let shared = SharedBackend::new(80, 24);
    let mut term = InlineTerminal::new_with(shared.clone(), 4, 80, 24).unwrap();
    let mut history = vec![Line::from("x".repeat(60))];
    term.append_transcript(&history, &history).unwrap();
    push_numbered(&mut term, &mut history, 60, "line");
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    assert!(term.scroll_event(&key(KeyCode::PageUp), &history).unwrap());
    let first = shared.row_text(0);
    assert_eq!(first, " line 21");
    push_numbered(&mut term, &mut history, 5, "new");
    assert_eq!(shared.row_text(0), first);
    shared.resize(40, 18);
    term.reflow_on_resize(40, 18, 4, &history, || shared.clone()).unwrap();
    assert_eq!(shared.row_text(0), first.trim_start());
    assert!(!term.scroll_event(&key(KeyCode::Char('q')), &history).unwrap());
    assert_eq!(shared.row_text(13), "new 04");
    assert_eq!(term.reading_hint(), None);
}
