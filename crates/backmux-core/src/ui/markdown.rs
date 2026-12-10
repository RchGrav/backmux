//! Streaming-safe Markdown renderer for agent transcript lines.
//!
//! Renders headings, inline bold/italic/code/links, fenced code blocks (without
//! fence lines), and box-drawn tables into styled `ratatui::text::Line`s.
//! Unclosed fenced code blocks stream line-by-line immediately as code without
//! buffering or reflowing earlier transcript rows.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::markdown_table::{is_table_candidate, is_table_separator, render_table};

const CODE_COLOR: Color = Color::Cyan;
const LINK_COLOR: Color = Color::Cyan;
const RULE_COLOR: Color = Color::DarkGray;

/// Stateful line-by-line Markdown renderer for one streaming agent message.
#[derive(Debug)]
pub struct MarkdownStream {
    in_code: bool,
    fence_char: char,
    fence_len: usize,
    table_buf: Vec<String>,
    max_width: usize,
}

impl Default for MarkdownStream {
    fn default() -> Self {
        Self {
            in_code: false,
            fence_char: '`',
            fence_len: 0,
            table_buf: Vec::new(),
            max_width: 80,
        }
    }
}

impl MarkdownStream {
    /// Updates the target terminal width for scaling tables and horizontal rules.
    pub fn set_width(&mut self, width: u16) {
        self.max_width = usize::from(width.max(20));
    }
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
        out.push(render_block_line(line, self.max_width));
        out
    }

    /// Flushes any pending buffered table block without closing an open code
    /// fence (so fenced code survives a mid-message tool call).
    pub fn flush_tables(&mut self) -> Vec<Line<'static>> {
        self.flush_table()
    }

    /// Resets any unclosed code fence at a turn boundary.
    pub fn reset_code_fence(&mut self) {
        self.in_code = false;
        self.fence_len = 0;
    }

    /// Flushes pending tables and resets any unclosed code fence.
    pub fn finish(&mut self) -> Vec<Line<'static>> {
        let out = self.flush_table();
        self.reset_code_fence();
        out
    }

    /// Renders a partial (not-yet-newline-terminated) line for the live area.
    pub fn render_live(&self, partial: &str) -> Line<'static> {
        if self.in_code {
            render_code_line(partial)
        } else {
            render_block_line(partial, self.max_width)
        }
    }

    fn flush_table(&mut self) -> Vec<Line<'static>> {
        if self.table_buf.is_empty() {
            return Vec::new();
        }
        let raw = std::mem::take(&mut self.table_buf);
        if raw.len() >= 2 && is_table_separator(&raw[1]) {
            render_table(&raw, self.max_width)
        } else {
            raw.iter().map(|l| render_block_line(l, self.max_width)).collect()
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

fn render_block_line(line: &str, max_width: usize) -> Line<'static> {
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
    // Horizontal rules (`---`, `***`, `___`) scaled to terminal width.
    let t = line.trim();
    if t.len() >= 3
        && (t.chars().all(|c| c == '-' || c == ' ') && t.chars().filter(|&c| c == '-').count() >= 3
            || t.chars().all(|c| c == '*' || c == ' ')
                && t.chars().filter(|&c| c == '*').count() >= 3
            || t.chars().all(|c| c == '_' || c == ' ')
                && t.chars().filter(|&c| c == '_').count() >= 3)
    {
        return Line::from(Span::styled(
            "─".repeat(max_width.clamp(16, 72)),
            Style::default().fg(RULE_COLOR),
        ));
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

        // Link: [label](url) — skip code indexing like `arr[0](x)`.
        if bytes[i] == b'[' && is_word_boundary_before(text, i) {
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

        // Bold: **...** (left-flanking opener, right-flanking closer).
        if bytes[i] == b'*'
            && i + 2 < bytes.len()
            && bytes[i + 1] == b'*'
            && bytes[i + 2] != b'*'
            && bytes[i + 2] != b' '
        {
            if let Some(end) = find_closing_double_star(text, i + 2) {
                flush(&mut plain, &mut spans);
                let bold_style = base.add_modifier(Modifier::BOLD);
                spans.extend(render_inline(&text[i + 2..end], bold_style));
                i = end + 2;
                continue;
            }
        }

        // Italic: *...* (never consumes `**` runs as opener or closer).
        if bytes[i] == b'*'
            && (i == 0 || bytes[i - 1] != b'*')
            && i + 1 < bytes.len()
            && bytes[i + 1] != b'*'
            && bytes[i + 1] != b' '
        {
            if let Some(end) = find_closing_single_star(text, i + 1) {
                flush(&mut plain, &mut spans);
                let italic_style = base.add_modifier(Modifier::ITALIC);
                spans.extend(render_inline(&text[i + 1..end], italic_style));
                i = end + 1;
                continue;
            }
        }

        // Underscore runs: skip `__` (e.g. `__init__.py`, `__main__`) intact,
        // and only italicize single `_..._` at word boundaries.
        if bytes[i] == b'_' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'_' {
                while i < bytes.len() && bytes[i] == b'_' {
                    plain.push('_');
                    i += 1;
                }
                continue;
            }
            if is_word_boundary_before(text, i)
                && i + 1 < bytes.len()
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
    let looks_like_url = url.contains("://")
        || url.contains('/')
        || url.contains('.')
        || url.starts_with('#')
        || url.starts_with("mailto:");
    if label.is_empty() || url.contains(' ') || !looks_like_url {
        return None;
    }
    Some((label, url, close_paren + 1))
}

fn find_closing_single_star(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len()).find(|&j| {
        bytes[j] == b'*'
            && j > from
            && bytes[j - 1] != b' '
            && bytes[j - 1] != b'*'
            && bytes.get(j + 1) != Some(&b'*')
    })
}

fn find_closing_double_star(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len().saturating_sub(1)).find(|&j| {
        bytes[j] == b'*'
            && bytes[j + 1] == b'*'
            && j > from
            && bytes[j - 1] != b' '
            && bytes[j - 1] != b'*'
            && bytes.get(j + 2) != Some(&b'*')
    })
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
    fn preserves_identifiers_star_args_and_code_indexing() {
        for raw in [
            "src/file_01_test.c",
            "__init__.py and __main__",
            "use *args and **kwargs here",
            "see arr[0](x) now",
        ] {
            let spans = render_inline(raw, Style::default());
            let joined: String = spans.iter().map(|s| s.content.as_ref()).collect();
            assert_eq!(joined, raw, "mangled input: {raw}");
        }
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
