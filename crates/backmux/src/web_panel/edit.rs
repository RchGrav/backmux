//! In-place editing for the Server window. Passwords use their own masked input.
use super::{WebAction, WebPanel};
use unicode_width::UnicodeWidthChar;

impl WebPanel {
    pub(super) fn edit_text(&mut self, key: &[u8]) -> WebAction {
        let text = &mut self.edit_buf;
        // The insertion point is always on a UTF-8 boundary.
        let pos = self.edit_cursor;
        let prev = || text[..pos].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = || pos + text[pos..].chars().next().map_or(0, char::len_utf8);
        self.edit_cursor = match key {
            b"\x1b[D" | b"\x1bOD" | b"\x02" => prev(),
            b"\x1b[C" | b"\x1bOC" | b"\x06" => next(),
            b"\x1b[H" | b"\x1bOH" | b"\x1b[1~" | b"\x1b[7~" | b"\x01" => 0,
            b"\x1b[F" | b"\x1bOF" | b"\x1b[4~" | b"\x1b[8~" | b"\x05" => text.len(),
            b"\x7f" | b"\x08" => {
                let start = prev();
                text.replace_range(start..pos, "");
                start
            }
            b"\x1b[3~" | b"\x04" => {
                let end = next();
                text.replace_range(pos..end, "");
                pos
            }
            b"\x15" => {
                text.clear();
                0
            }
            _ => {
                let Ok(input) = std::str::from_utf8(key) else {
                    return WebAction::None;
                };
                if input.is_empty() || input.chars().any(char::is_control) {
                    return WebAction::None;
                }
                let start = if self.setup.replace {
                    text.clear();
                    0
                } else {
                    pos
                };
                text.insert_str(start, input);
                start + input.len()
            }
        };
        self.setup.replace = false;
        self.notice = None;
        WebAction::Redraw
    }

    pub(super) fn edit_view(&self, width: usize) -> (String, usize) {
        let (left, right) = self.edit_buf.split_at(self.edit_cursor);
        let mut start = left.len();
        let mut col = 0;
        for (i, ch) in left.char_indices().rev() {
            let cells = ch.width().unwrap_or(0);
            if col + cells >= width {
                break;
            }
            col += cells;
            start = i;
        }
        let mut visible = left[start..].to_owned();
        let mut used = col;
        for ch in right.chars() {
            used += ch.width().unwrap_or(0);
            if used > width {
                break;
            }
            visible.push(ch);
        }
        (visible, col)
    }
}
