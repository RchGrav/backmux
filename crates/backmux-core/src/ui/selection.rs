//! Keep the highlighted choice visible in a short pane. Use the same row
//! ranges for drawing and pointer input, including wrapped descriptions.

use std::cell::Cell;
use std::ops::Range;

use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::Paragraph;
use ratatui::Frame;

#[derive(Default)]
pub struct Selection {
    pub(super) lines: Vec<Line<'static>>,
    choices: Vec<Range<usize>>,
    selected: usize,
    footer: usize,
    opens: bool,
    hits: Cell<Option<Rows>>,
}

#[derive(Default)]
pub(super) struct Rows {
    area: Rect,
    targets: Vec<Option<usize>>,
    selected: usize,
    stale: bool,
    opens: bool,
}

impl Rows {
    /// A click highlights a row. Confirming a launch or a policy change
    /// always requires the keyboard, even after a redraw or a resize.
    pub fn keys(&mut self, e: MouseEvent) -> Vec<KeyCode> {
        if !self.area.contains((e.column, e.row).into()) {
            return vec![];
        }
        match e.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                // The visible range can change before a queued click arrives.
                self.stale = true;
                vec![if e.kind == MouseEventKind::ScrollDown {
                    KeyCode::Down
                } else {
                    KeyCode::Up
                }]
            }
            MouseEventKind::Down(MouseButton::Left) if !self.stale => {
                let Some(&Some(to)) = self.targets.get((e.row - self.area.y) as usize) else {
                    return vec![];
                };
                let from = std::mem::replace(&mut self.selected, to);
                let key = if to < from {
                    KeyCode::Up
                } else {
                    KeyCode::Down
                };
                let mut keys = vec![key; to.abs_diff(from)];
                if self.opens {
                    // Only a list whose items open another selector opts in.
                    // Ignore further clicks until that selector has drawn.
                    self.stale = true;
                    keys.push(KeyCode::Enter);
                }
                keys
            }
            _ => vec![],
        }
    }
}

impl Selection {
    /// First-run choices can span multiple rows.
    pub fn choice(&mut self, start: usize, selected: bool) {
        if selected {
            self.selected = self.choices.len();
        }
        self.choices.push(start..self.lines.len());
    }

    pub fn finish(&mut self) {
        self.footer = self.lines.len();
    }

    pub fn single_rows(
        lines: Vec<Line<'static>>,
        rows: Range<usize>,
        selected: usize,
        hints: usize,
    ) -> Self {
        let end = rows.end.min(lines.len());
        Self {
            choices: (rows.start..end).map(|i| i..i + 1).collect(),
            selected,
            footer: lines.len().saturating_sub(hints),
            lines,
            opens: false,
            hits: Cell::default(),
        }
    }

    pub(super) fn open_on_click(mut self) -> Self {
        self.opens = true;
        self
    }

    pub fn height(&self, limit: u16) -> u16 {
        self.lines.len().min(limit as usize) as u16
    }

    pub(super) fn take_rows(&self) -> Option<Rows> {
        self.hits.take()
    }

    // Keep the heading, the selection and the key hints. Show the text
    // below the choices (a preview, a folder field or an error) before
    // adding neighboring choices. Prefer complete rows of wrapped text.
    fn visible(&self, height: usize) -> Vec<usize> {
        let n = self.lines.len();
        let Some(sel) = self.choices.get(self.selected) else {
            return (0..n.min(height)).collect();
        };
        if n <= height {
            return (0..n).collect();
        }
        if height < 2 {
            return sel.clone().take(height).collect();
        }
        let first = self.choices[0].start;
        let after = self.choices.last().unwrap().end;
        let footer = self.footer.max(after);
        let head = first.min(1).min(height.saturating_sub(2));
        let hints = (n - footer).min(height.saturating_sub(head + 1)).min(2);
        let mut room = height - head - hints;
        let mut items = sel.start..sel.end.min(sel.start + room);
        room -= items.len();
        let details = (footer - after).min(room);
        room -= details;
        // Include a complete question when there is space for a nearby choice.
        let mut heading = if first - head + 1 < room { first } else { head };
        room -= heading - head;
        let (mut above, mut below) = (self.selected, self.selected + 1);
        while room > 0 {
            let mut added = false;
            if above > 0 {
                let prev = &self.choices[above - 1];
                if prev.len() <= room {
                    items.start = prev.start;
                    room -= prev.len();
                    above -= 1;
                    added = true;
                }
            }
            if let Some(next) = self.choices.get(below) {
                if next.len() <= room {
                    items.end = next.end;
                    room -= next.len();
                    below += 1;
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
        if first - heading <= room {
            heading = first;
        }
        (0..heading)
            .chain(items)
            .chain(footer - details..footer)
            .chain(footer..footer + hints)
            .collect()
    }

    pub fn draw(&self, frame: &mut Frame<'_>, area: Rect) {
        let indices = self.visible(area.height as usize);
        let shown: Vec<_> = indices.iter().map(|&i| self.lines[i].clone()).collect();
        if !self.choices.is_empty() {
            let targets = indices
                .iter()
                .map(|i| {
                    let index = self.choices.partition_point(|r| r.end <= *i);
                    self.choices
                        .get(index)
                        .filter(|r| r.contains(i))
                        .map(|_| index)
                })
                .collect();
            self.hits.set(Some(Rows {
                area,
                targets,
                selected: self.selected,
                stale: false,
                opens: self.opens,
            }));
        }
        frame.render_widget(Paragraph::new(shown), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::{backend::TestBackend, Terminal};

    fn panel() -> Selection {
        let mut panel = Selection::default();
        panel.lines.push("Header".into());
        for n in 0..8 {
            let start = panel.lines.len();
            panel.lines.push(format!("Option {n}").into());
            panel.lines.push(format!("Detail {n}").into());
            panel.choice(start, n == 6);
        }
        panel.lines.push("Error".into());
        panel.finish();
        panel.lines.push("Enter Apply · Esc Close".into());
        panel
    }

    #[test]
    fn shrinking_keeps_the_selection_and_hints_in_order() {
        let panel = panel();
        for height in 0..=22 {
            let shown = panel.visible(height);
            assert!(shown.len() <= height);
            assert!(shown.windows(2).all(|p| p[0] < p[1]));
            assert!(height == 0 || shown.contains(&13));
            assert!(height < 2 || shown.contains(&18));
            assert!(height < 5 || shown.contains(&17));
        }
    }

    #[test]
    fn opening_a_nested_selector_consumes_the_previous_hit_map() {
        let panel = panel().open_on_click();
        let mut terminal = Terminal::new(TestBackend::new(48, 16)).unwrap();
        terminal
            .draw(|f| panel.draw(f, Rect::new(4, 5, 39, 9)))
            .unwrap();
        let mut rows = panel.take_rows().unwrap();
        let click = MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 7,
            row: 7,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(rows.keys(click), vec![KeyCode::Up, KeyCode::Enter]);
        assert!(rows.keys(click).is_empty());
    }

    #[test]
    fn click_wrapped_rows_inside_an_offset_viewport_without_confirming() {
        let panel = panel();
        let mut terminal = Terminal::new(TestBackend::new(48, 16)).unwrap();
        terminal
            .draw(|f| panel.draw(f, Rect::new(4, 5, 39, 9)))
            .unwrap();
        let mut rows = panel.take_rows().unwrap();
        let click = |row| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 7,
            row,
            modifiers: KeyModifiers::NONE,
        };
        assert!(rows.keys(click(4)).is_empty());
        assert!(rows.keys(click(5)).is_empty());
        assert_eq!(rows.keys(click(7)), vec![KeyCode::Up]);
        assert!(rows.keys(click(6)).is_empty());
        assert_eq!(rows.keys(click(10)), vec![KeyCode::Down; 2]);
        assert!(rows.keys(click(13)).is_empty());
        assert_eq!(
            rows.keys(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                ..click(9)
            }),
            vec![KeyCode::Up]
        );
        assert!(rows.keys(click(9)).is_empty());
    }
}
