//! Display-width wrapping for the multi-line input box and transcript lines.
//!
//! Uses ratatui's `Span::raw(...).width()` so character and string cell widths
//! match terminal rendering exactly (ASCII = 1, CJK/wide = 2, combining = 0).

use ratatui::style::Style;
use ratatui::text::{Line, Span};

/// Terminal display width of `s` in cells.
pub fn display_width(s: &str) -> usize {
    Span::raw(s).width()
}

/// Terminal display width of a single Unicode scalar value in cells.
pub fn char_display_width(c: char) -> usize {
    let mut buf = [0u8; 4];
    let s: &str = c.encode_utf8(&mut buf);
    Span::raw(s).width()
}

/// Maximum visible rows for the input box: `min(10, screen_height / 3)`,
/// at least 1, and never exceeding the rows left after rules and status.
pub fn max_input_rows(term_height: u16) -> usize {
    let cap = (usize::from(term_height) / 3).clamp(1, 10);
    let room = usize::from(term_height.saturating_sub(3)).max(1);
    cap.min(room)
}

/// One visual/screen row produced by wrapping a logical input line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisualLine {
    pub logical_row: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    /// True only for the very first visual row of the input (`logical_row == 0 && start_byte == 0`).
    pub is_first: bool,
    /// True when the logical line continues on the next visual row (soft wrap).
    pub soft_wrapped: bool,
}

/// Wrapped layout of an `InputState` at a given inner box width.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedInput {
    pub rows: Vec<VisualLine>,
    pub cursor_vrow: usize,
    pub cursor_vcol: usize,
}

/// Wraps `lines` to `inner_width` display columns and maps `(cursor_row, cursor_byte)`
/// to `(cursor_vrow, cursor_vcol)`.
pub fn wrap_input(
    lines: &[String],
    cursor_row: usize,
    cursor_byte: usize,
    inner_width: usize,
) -> WrappedInput {
    let width = inner_width.max(1);
    let mut rows = Vec::new();
    let mut cursor_vrow = 0usize;
    let mut cursor_vcol = 0usize;

    for (logical_row, line) in lines.iter().enumerate() {
        let ranges = wrap_logical_line(line, width);
        let seg_count = ranges.len();
        let mut cursor_placed = false;

        for (seg_idx, (start_byte, end_byte)) in ranges.into_iter().enumerate() {
            let soft_wrapped = seg_idx + 1 < seg_count;
            let vrow_idx = rows.len();
            rows.push(VisualLine {
                logical_row,
                start_byte,
                end_byte,
                is_first: logical_row == 0 && seg_idx == 0,
                soft_wrapped,
            });
            if logical_row == cursor_row && !cursor_placed {
                let in_seg = if soft_wrapped {
                    cursor_byte >= start_byte && cursor_byte < end_byte
                } else {
                    cursor_byte >= start_byte && cursor_byte <= end_byte
                };
                if in_seg {
                    cursor_vrow = vrow_idx;
                    cursor_vcol = display_width(&line[start_byte..cursor_byte]);
                    cursor_placed = true;
                }
            }
        }
    }

    if rows.is_empty() {
        rows.push(VisualLine {
            logical_row: 0,
            start_byte: 0,
            end_byte: 0,
            is_first: true,
            soft_wrapped: false,
        });
    }

    WrappedInput {
        rows,
        cursor_vrow,
        cursor_vcol,
    }
}

/// Splits one logical input line into contiguous half-open byte ranges covering
/// `0..line.len()`, wrapping at spaces where possible and falling back to char
/// boundaries for words wider than `width`. Adds a trailing empty range when the
/// final segment fills `width` exactly so the cursor lands on the next row.
fn wrap_logical_line(line: &str, width: usize) -> Vec<(usize, usize)> {
    if line.is_empty() {
        return vec![(0, 0)];
    }
    let mut out = Vec::new();
    let mut seg_start = 0usize;

    while seg_start < line.len() {
        let mut cur_w = 0usize;
        let mut last_space_end: Option<usize> = None;
        let mut split_at: Option<usize> = None;

        for (rel_idx, ch) in line[seg_start..].char_indices() {
            let abs_idx = seg_start + rel_idx;
            let cw = char_display_width(ch);
            if cur_w > 0 && cur_w + cw > width {
                split_at = Some(last_space_end.unwrap_or(abs_idx));
                break;
            }
            cur_w += cw;
            if ch == ' ' {
                last_space_end = Some(abs_idx + ch.len_utf8());
            }
        }

        match split_at {
            Some(end) if end > seg_start => {
                out.push((seg_start, end));
                seg_start = end;
            }
            Some(_) => {
                // Single char wider than `width`: advance by one char to guarantee progress.
                let next = line[seg_start..]
                    .chars()
                    .next()
                    .map(|c| seg_start + c.len_utf8())
                    .unwrap_or(line.len());
                out.push((seg_start, next));
                seg_start = next;
            }
            None => {
                out.push((seg_start, line.len()));
                if cur_w >= width {
                    out.push((line.len(), line.len()));
                }
                break;
            }
        }
    }

    out
}

/// Finds the byte offset within `line[row.start_byte..row.end_byte]` whose
/// display column is closest to (and not exceeding) `target_vcol`. For a
/// soft-wrapped row, stops before `row.end_byte` so the cursor remains on `row`.
pub fn byte_col_for_visual_col(line: &str, row: &VisualLine, target_vcol: usize) -> usize {
    let slice = &line[row.start_byte..row.end_byte];
    let max_byte = if row.soft_wrapped {
        slice
            .char_indices()
            .next_back()
            .map(|(i, _)| row.start_byte + i)
            .unwrap_or(row.start_byte)
    } else {
        row.end_byte
    };

    let mut w = 0usize;
    let mut best = row.start_byte;
    for (rel_idx, ch) in slice.char_indices() {
        let abs = row.start_byte + rel_idx;
        if abs > max_byte {
            break;
        }
        best = abs;
        let cw = char_display_width(ch);
        if w + cw > target_vcol {
            return best;
        }
        w += cw;
        let next = abs + ch.len_utf8();
        if next <= max_byte {
            best = next;
        }
    }
    best
}

/// Wraps styled transcript `lines` cleanly to `width` display columns.
/// The returned `Vec<Line<'static>>` has the exact row count to pass to
/// `Terminal::insert_before`, so no line is ever silently clipped.
pub fn wrap_styled_lines(lines: &[Line<'static>], width: u16) -> Vec<Line<'static>> {
    let max_w = usize::from(width.max(1));
    let mut out = Vec::new();
    for line in lines {
        wrap_one_styled_line(line, max_w, &mut out);
    }
    out
}

fn wrap_one_styled_line(line: &Line<'static>, max_w: usize, out: &mut Vec<Line<'static>>) {
    // Flatten styled characters (expanding tabs to 4 spaces, and treating
    // emoji + U+FE0F variation selector as a width-2 cluster).
    let mut chars: Vec<(char, usize, Style)> = Vec::new();
    for span in &line.spans {
        let style = line.style.patch(span.style);
        let mut iter = span.content.chars().peekable();
        while let Some(ch) = iter.next() {
            if ch == '\t' {
                for _ in 0..4 {
                    chars.push((' ', 1, style));
                }
            } else if iter.peek() == Some(&'\u{fe0f}') {
                iter.next();
                let mut cluster = String::with_capacity(8);
                cluster.push(ch);
                cluster.push('\u{fe0f}');
                let w = display_width(&cluster).max(2);
                chars.push((ch, w, style));
                chars.push(('\u{fe0f}', 0, style));
            } else {
                chars.push((ch, char_display_width(ch), style));
            }
        }
    }
    if chars.is_empty() {
        out.push(Line::from("").style(line.style));
        return;
    }

    let hang = list_hanging_indent(&chars).min(max_w / 2);
    let mut start = 0usize;
    let mut row_idx = 0usize;
    while start < chars.len() {
        let indent = if row_idx == 0 { 0 } else { hang };
        let budget = max_w.saturating_sub(indent).max(1);
        let mut cur_w = 0usize;
        let mut last_space: Option<usize> = None;
        let mut last_slash: Option<usize> = None;
        let mut end = chars.len();
        for (i, &(ch, cw, _)) in chars.iter().enumerate().skip(start) {
            if cur_w > 0 && cur_w + cw > budget {
                end = match last_space {
                    Some(sp) if sp > start => sp,
                    _ => match last_slash {
                        Some(sl) if sl > start => sl,
                        _ => i,
                    },
                };
                break;
            }
            cur_w += cw;
            if ch == ' ' {
                last_space = Some(i + 1);
            } else if ch == '/' {
                last_slash = Some(i + 1);
            }
        }
        if end == start {
            end = (start + 1).min(chars.len());
        }
        // Trim trailing space at a word-wrap break so the wrapped row looks clean.
        let emit_end = if end < chars.len() && chars[end - 1].0 == ' ' && end - 1 > start {
            end - 1
        } else {
            end
        };
        let mut built = build_styled_line(&chars[start..emit_end], indent, line.style);
        built = built.style(line.style);
        out.push(built);
        start = end;
        row_idx += 1;
    }
}

/// Detects a Markdown bullet (`- `, `* `), numbered (`1. `), or user prompt
/// (`> `) prefix and returns its hanging-indent width in display columns.
fn list_hanging_indent(chars: &[(char, usize, Style)]) -> usize {
    if chars.len() >= 2 && chars[0].0 == '>' && chars[1].0 == ' ' {
        return 2;
    }
    let mut i = 0usize;
    while i < chars.len() && chars[i].0 == ' ' {
        i += 1;
    }
    if i >= chars.len() {
        return 0;
    }
    // Bullet list: `- ` or `* `
    if matches!(chars[i].0, '-' | '*' | '•' | '│') && i + 1 < chars.len() && chars[i + 1].0 == ' ' {
        return i + 2;
    }
    // Numbered list: `1. ` or `12. `
    let mut j = i;
    while j < chars.len() && chars[j].0.is_ascii_digit() {
        j += 1;
    }
    if j > i && j + 1 < chars.len() && chars[j].0 == '.' && chars[j + 1].0 == ' ' {
        return j + 2;
    }
    0
}

fn build_styled_line(
    slice: &[(char, usize, Style)],
    indent: usize,
    base_style: Style,
) -> Line<'static> {
    if slice.is_empty() && indent == 0 {
        return Line::from("").style(base_style);
    }
    let mut spans = Vec::new();
    if indent > 0 {
        spans.push(Span::styled(" ".repeat(indent), base_style));
    }
    if slice.is_empty() {
        return Line::from(spans);
    }
    let mut cur_style = slice[0].2;
    let mut buf = String::new();
    for &(ch, _, style) in slice {
        if style != cur_style {
            spans.push(Span::styled(std::mem::take(&mut buf), cur_style));
            cur_style = style;
        }
        buf.push(ch);
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, cur_style));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_long_words_and_spaces_with_exact_cursor_mapping() {
        let lines = vec!["hello world".to_string()];
        let w = wrap_input(&lines, 0, 11, 7);
        assert_eq!(w.rows.len(), 2);
        assert_eq!(&lines[0][w.rows[0].start_byte..w.rows[0].end_byte], "hello ");
        assert_eq!(&lines[0][w.rows[1].start_byte..w.rows[1].end_byte], "world");
        assert_eq!((w.cursor_vrow, w.cursor_vcol), (1, 5));

        // Cursor right at start of "world" lands on row 1 col 0.
        let w2 = wrap_input(&lines, 0, 6, 7);
        assert_eq!((w2.cursor_vrow, w2.cursor_vcol), (1, 0));
    }

    #[test]
    fn handles_wide_utf8_characters_by_display_width() {
        // Each CJK char is 2 cells wide: 3 chars = 6 cells. At width 5, wraps after 2 chars (4 cells).
        let lines = vec!["中文測".to_string()];
        let w = wrap_input(&lines, 0, lines[0].len(), 5);
        assert_eq!(w.rows.len(), 2);
        assert_eq!(&lines[0][w.rows[0].start_byte..w.rows[0].end_byte], "中文");
        assert_eq!(&lines[0][w.rows[1].start_byte..w.rows[1].end_byte], "測");
        assert_eq!((w.cursor_vrow, w.cursor_vcol), (1, 2));
    }

    #[test]
    fn max_input_rows_follows_min_10_or_third_of_height() {
        assert_eq!(max_input_rows(24), 8);
        assert_eq!(max_input_rows(40), 10);
        assert_eq!(max_input_rows(30), 10);
        assert_eq!(max_input_rows(12), 4);
        assert_eq!(max_input_rows(4), 1);
    }

    #[test]
    fn styled_line_wrap_never_truncates_long_paragraphs() {
        let long = "This paragraph is deliberately long so that it wraps across several rows \
                    of the terminal without losing a single character at the end.";
        let wrapped = wrap_styled_lines(&[Line::from(long)], 40);
        assert!(wrapped.len() >= 4);
        let rejoined: String = wrapped
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(rejoined, long);
        assert!(wrapped.iter().all(|l| l.width() <= 40));
    }
}
