//! Streaming-safe Markdown renderer for agent transcript lines.
//!
//! Renders headings, inline bold/italic/code/links, fenced code blocks (without
//! fence lines), and box-drawn tables into styled `ratatui::text::Line`s.
//! Unclosed fenced code blocks stream line-by-line immediately as code without
//! buffering or reflowing earlier transcript rows.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::input_wrap::display_width;

const CODE_COLOR: Color = Color::Cyan;
const LINK_COLOR: Color = Color::Cyan;
const RULE_COLOR: Color = Color::DarkGray;

/// Stateful line-by-line Markdown renderer for one streaming agent message.
#[derive(Debug, Default)]
pub struct MarkdownStream {
    in_code: bool,
    fence_char: char,
    fence_len: usize,
    table_buf: Vec<String>,
}

impl MarkdownStream {
    /// Feeds one completed line (without trailing `\n`) and returns any styled
    /// lines ready to print immediately.
    pub fn push_line(&mut self, line: &str) -> Vec<Line<'static>> {
        if self.in_code {
            if is_closing_fence(line, self.fence_char, self.fence_len) {
                self.in_code = false;
                self.fence_len = 0;
                return Vec::new();
            }
            return vec![render_code_line(line)];
        }

        if let Some((ch, len)) = parse_opening_fence(line) {
            let out = self.flush_table();
            self.in_code = true;
            self.fence_char = ch;
            self.fence_len = len;
            // Suppress the opening fence line itself.
            return out;
        }

        if is_table_candidate(line) {
            self.table_buf.push(line.to_string());
            return Vec::new();
        }

        let mut out = self.flush_table();
        out.push(render_block_line(line));
        out
    }

    /// Flushes any pending buffered table block when the agent message closes.
    /// Does not emit closing fences for unclosed code blocks.
    pub fn finish(&mut self) -> Vec<Line<'static>> {
        let out = self.flush_table();
        self.in_code = false;
        self.fence_len = 0;
        out
    }

    /// Renders a partial (not-yet-newline-terminated) line for the live area.
    pub fn render_live(&self, partial: &str) -> Line<'static> {
        if self.in_code {
            render_code_line(partial)
        } else {
            render_block_line(partial)
        }
    }

    fn flush_table(&mut self) -> Vec<Line<'static>> {
        if self.table_buf.is_empty() {
            return Vec::new();
        }
        let raw = std::mem::take(&mut self.table_buf);
        if raw.len() >= 2 && is_table_separator(&raw[1]) {
            render_table(&raw)
        } else {
            raw.iter().map(|l| render_block_line(l)).collect()
        }
    }
}

fn parse_opening_fence(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == first).count();
    if len < 3 {
        return None;
    }
    // Backtick fences cannot have backticks in the info string.
    let rest = &trimmed[len..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    Some((first, len))
}

fn is_closing_fence(line: &str, ch: char, min_len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    len >= min_len && trimmed[len..].trim().is_empty()
}

fn render_code_line(line: &str) -> Line<'static> {
    Line::from(vec![
        Span::raw("  "),
        Span::styled(line.to_string(), Style::default().fg(CODE_COLOR)),
    ])
}

fn is_table_candidate(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.len() >= 2 && t[1..].contains('|')
}

fn split_table_cells(line: &str) -> Vec<String> {
    let mut t = line.trim();
    if let Some(s) = t.strip_prefix('|') {
        t = s;
    }
    if let Some(s) = t.strip_suffix('|') {
        t = s;
    }
    t.split('|').map(|c| c.trim().to_string()).collect()
}

fn is_table_separator(line: &str) -> bool {
    let cells = split_table_cells(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            !c.is_empty()
                && c.contains('-')
                && c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
}

fn render_table(raw: &[String]) -> Vec<Line<'static>> {
    let header = split_table_cells(&raw[0]);
    let body: Vec<Vec<String>> = raw[2..].iter().map(|r| split_table_cells(r)).collect();
    let cols = header
        .len()
        .max(body.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return Vec::new();
    }

    let mut widths = vec![0usize; cols];
    for (i, cell) in header.iter().enumerate() {
        let plain = strip_inline_width(cell);
        widths[i] = widths[i].max(plain);
    }
    for row in &body {
        for (i, cell) in row.iter().enumerate() {
            let plain = strip_inline_width(cell);
            widths[i] = widths[i].max(plain);
        }
    }

    let rule_style = Style::default().fg(RULE_COLOR);
    let make_rule = |left: &str, mid: &str, right: &str| -> Line<'static> {
        let mut s = String::from(left);
        for (i, &w) in widths.iter().enumerate() {
            if i > 0 {
                s.push_str(mid);
            }
            s.push_str(&"─".repeat(w + 2));
        }
        s.push_str(right);
        Line::from(Span::styled(s, rule_style))
    };

    let make_row = |cells: &[String], base: Style| -> Line<'static> {
        let mut spans = vec![Span::styled("│", rule_style)];
        for (i, &w) in widths.iter().enumerate() {
            let cell = cells.get(i).map(String::as_str).unwrap_or("");
            let cell_spans = render_inline(cell, base);
            let used: usize = cell_spans.iter().map(|s| display_width(&s.content)).sum();
            let pad = w.saturating_sub(used);
            spans.push(Span::raw(" "));
            spans.extend(cell_spans);
            spans.push(Span::raw(" ".repeat(pad + 1)));
            spans.push(Span::styled("│", rule_style));
        }
        Line::from(spans)
    };

    let mut out = Vec::with_capacity(body.len() + 4);
    out.push(make_rule("┌", "┬", "┐"));
    out.push(make_row(&header, Style::default().add_modifier(Modifier::BOLD)));
    out.push(make_rule("├", "┼", "┤"));
    for row in &body {
        out.push(make_row(row, Style::default()));
    }
    out.push(make_rule("└", "┴", "┘"));
    out
}

fn strip_inline_width(text: &str) -> usize {
    render_inline(text, Style::default())
        .iter()
        .map(|s| display_width(&s.content))
        .sum()
}

fn render_block_line(line: &str) -> Line<'static> {
    if line.trim().is_empty() {
        return Line::from("");
    }
    // ATX headings: `#`..`######` followed by space.
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() <= 3 {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let rest = &trimmed[hashes..];
            if rest.is_empty() || rest.starts_with(' ') {
                let heading = rest.trim_start_matches(' ').trim_end_matches('#').trim_end();
                let style = Style::default().add_modifier(Modifier::BOLD);
                return Line::from(render_inline(heading, style));
            }
        }
    }
    // Horizontal rules (`---`, `***`, `___`).
    let t = line.trim();
    if t.len() >= 3
        && (t.chars().all(|c| c == '-' || c == ' ') && t.chars().filter(|&c| c == '-').count() >= 3
            || t.chars().all(|c| c == '*' || c == ' ')
                && t.chars().filter(|&c| c == '*').count() >= 3
            || t.chars().all(|c| c == '_' || c == ' ')
                && t.chars().filter(|&c| c == '_').count() >= 3)
    {
        return Line::from(Span::styled("─".repeat(40), Style::default().fg(RULE_COLOR)));
    }
    Line::from(render_inline(line, Style::default()))
}

/// Parses inline Markdown spans (`**bold**`, `*italic*`, `_italic_`, `` `code` ``,
/// `[label](url)`) without external crates.
pub fn render_inline(text: &str, base: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut plain = String::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    let flush = |plain: &mut String, spans: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            spans.push(Span::styled(std::mem::take(plain), base));
        }
    };

    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`' {
            if let Some(rel_end) = text[i + 1..].find('`') {
                let end = i + 1 + rel_end;
                flush(&mut plain, &mut spans);
                let code_style = base.fg(CODE_COLOR);
                spans.push(Span::styled(text[i + 1..end].to_string(), code_style));
                i = end + 1;
                continue;
            }
        }

        // Link: [label](url)
        if bytes[i] == b'[' {
            if let Some((label, url, next_i)) = parse_link(text, i) {
                flush(&mut plain, &mut spans);
                let link_style = base.fg(LINK_COLOR).add_modifier(Modifier::UNDERLINED);
                spans.push(Span::styled(label.to_string(), link_style));
                if !url.is_empty() {
                    spans.push(Span::styled(
                        format!(" ({url})"),
                        Style::default().fg(RULE_COLOR),
                    ));
                }
                i = next_i;
                continue;
            }
        }

        // Bold: **...**
        if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            if let Some(rel_end) = text[i + 2..].find("**") {
                if rel_end > 0 {
                    let end = i + 2 + rel_end;
                    flush(&mut plain, &mut spans);
                    let bold_style = base.add_modifier(Modifier::BOLD);
                    spans.extend(render_inline(&text[i + 2..end], bold_style));
                    i = end + 2;
                    continue;
                }
            }
        }

        // Italic: *...* (not followed by space, not `**`)
        if bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] != b'*' && bytes[i + 1] != b' ' {
            if let Some(end) = find_closing_delim(text, i + 1, b'*') {
                flush(&mut plain, &mut spans);
                let italic_style = base.add_modifier(Modifier::ITALIC);
                spans.extend(render_inline(&text[i + 1..end], italic_style));
                i = end + 1;
                continue;
            }
        }

        // Italic: _..._ (only at word boundary so snake_case is preserved)
        if bytes[i] == b'_'
            && is_word_boundary_before(text, i)
            && i + 1 < bytes.len()
            && bytes[i + 1] != b'_'
            && bytes[i + 1] != b' '
        {
            if let Some(end) = find_closing_underscore(text, i + 1) {
                flush(&mut plain, &mut spans);
                let italic_style = base.add_modifier(Modifier::ITALIC);
                spans.extend(render_inline(&text[i + 1..end], italic_style));
                i = end + 1;
                continue;
            }
        }

        let ch = text[i..].chars().next().unwrap();
        plain.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut plain, &mut spans);
    spans
}

fn parse_link(text: &str, start: usize) -> Option<(&str, &str, usize)> {
    let close_bracket = start + 1 + text[start + 1..].find(']')?;
    let after = close_bracket + 1;
    if text.as_bytes().get(after) != Some(&b'(') {
        return None;
    }
    let close_paren = after + 1 + text[after + 1..].find(')')?;
    let label = &text[start + 1..close_bracket];
    let url = &text[after + 1..close_paren];
    if label.is_empty() || url.contains(' ') {
        return None;
    }
    Some((label, url, close_paren + 1))
}

fn find_closing_delim(text: &str, from: usize, delim: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len()).find(|&j| bytes[j] == delim && j > from && bytes[j - 1] != b' ')
}

fn is_word_boundary_before(text: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    text[..idx]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

fn is_word_boundary_after(text: &str, idx: usize) -> bool {
    text[idx..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric())
}

fn find_closing_underscore(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len()).find(|&j| {
        bytes[j] == b'_'
            && j > from
            && bytes[j - 1] != b' '
            && is_word_boundary_after(text, j + 1)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_headings_inline_styles_and_links() {
        let mut md = MarkdownStream::default();
        let h = md.push_line("## Build Summary");
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].to_string(), "Build Summary");
        assert!(h[0].spans[0].style.add_modifier.contains(Modifier::BOLD));

        let p = md.push_line("The **build** has *it* and _em_ with `foo_bar()` in [docs](https://a.test).");
        let text = p[0].to_string();
        assert_eq!(text, "The build has it and em with foo_bar() in docs (https://a.test).");
        assert!(!text.contains("**") && !text.contains('`'));
    }

    #[test]
    fn preserves_snake_case_identifiers() {
        let spans = render_inline("src/file_01_test.c", Style::default());
        let joined: String = spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(joined, "src/file_01_test.c");
    }

    #[test]
    fn fenced_code_streams_immediately_without_fence_lines() {
        let mut md = MarkdownStream::default();
        assert!(md.push_line("```rust").is_empty());
        let l1 = md.push_line("fn main() {}");
        assert_eq!(l1.len(), 1);
        assert_eq!(l1[0].to_string(), "  fn main() {}");
        assert_eq!(l1[0].spans[1].style.fg, Some(CODE_COLOR));
        // Unclosed fence still renders live line as code:
        assert_eq!(md.render_live("let x = 1;").to_string(), "  let x = 1;");
        assert!(md.push_line("```").is_empty());
        let after = md.push_line("After");
        assert_eq!(after[0].to_string(), "After");
    }

    #[test]
    fn renders_box_drawn_table() {
        let mut md = MarkdownStream::default();
        assert!(md.push_line("| File | Delta |").is_empty());
        assert!(md.push_line("|------|-------|").is_empty());
        assert!(md.push_line("| a.c | +1 -0 |").is_empty());
        let out = md.finish();
        let rows: Vec<String> = out.iter().map(ToString::to_string).collect();
        assert_eq!(rows.len(), 5);
        assert!(rows[0].starts_with('┌') && rows[0].contains('┬') && rows[0].ends_with('┐'));
        assert!(rows[1].contains("File") && rows[1].contains("Delta"));
        assert!(rows[2].starts_with('├') && rows[2].contains('┼') && rows[2].ends_with('┤'));
        assert!(rows[3].contains("a.c") && rows[3].contains("+1 -0"));
        assert!(rows[4].starts_with('└') && rows[4].contains('┴') && rows[4].ends_with('┘'));
    }
}
