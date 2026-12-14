//! Streaming-safe Markdown renderer for agent transcript lines.
//!
//! Renders headings, inline bold/italic/code/links, fenced code blocks (without
//! fence lines), and box-drawn tables into styled `ratatui::text::Line`s.
//! Unclosed fenced code blocks stream line-by-line immediately as code without
//! buffering or reflowing earlier transcript rows.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::markdown_table::{is_table_candidate, is_table_separator, StreamingTable};

const CODE_COLOR: Color = Color::LightBlue;
const LINK_COLOR: Color = Color::Cyan;
const RULE_COLOR: Color = Color::DarkGray;

/// Stateful line-by-line Markdown renderer for one streaming agent message.
#[derive(Debug)]
pub struct MarkdownStream {
    in_code: bool,
    fence_char: char,
    fence_len: usize,
    /// Buffered header (and optional separator) before the first body row locks widths.
    table_pre: Vec<String>,
    active_table: Option<StreamingTable>,
    max_width: usize,
}

impl Default for MarkdownStream {
    fn default() -> Self {
        Self {
            in_code: false,
            fence_char: '`',
            fence_len: 0,
            table_pre: Vec::new(),
            active_table: None,
            max_width: 80,
        }
    }
}

impl MarkdownStream {
    /// True while inside a fenced code block.
    pub fn in_code_block(&self) -> bool {
        self.in_code
    }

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

        if let Some(table) = &self.active_table {
            if is_table_candidate(line) {
                return vec![table.push_row(line)];
            }
            let mut out = self.flush_table();
            out.push(render_block_line(line, self.max_width));
            return out;
        }

        if is_table_candidate(line) {
            match self.table_pre.len() {
                0 => {
                    self.table_pre.push(line.to_string());
                    return Vec::new();
                }
                1 => {
                    if is_table_separator(line) {
                        self.table_pre.push(line.to_string());
                        return Vec::new();
                    }
                    let out = self.flush_table();
                    self.table_pre.push(line.to_string());
                    return out;
                }
                _ => {
                    let pre = std::mem::take(&mut self.table_pre);
                    let (table, lines) =
                        StreamingTable::start(&pre[0], &pre[1], Some(line), self.max_width);
                    self.active_table = Some(table);
                    return lines;
                }
            }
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
        if let Some(table) = self.active_table.take() {
            return vec![table.finish()];
        }
        if self.table_pre.is_empty() {
            return Vec::new();
        }
        let pre = std::mem::take(&mut self.table_pre);
        if pre.len() == 2 && is_table_separator(&pre[1]) {
            let (table, mut lines) = StreamingTable::start(&pre[0], &pre[1], None, self.max_width);
            lines.push(table.finish());
            lines
        } else {
            pre.iter().map(|l| render_block_line(l, self.max_width)).collect()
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
                let rest = rest.trim();
                let stem = rest.trim_end_matches('#');
                let heading = if stem.ends_with(' ') { stem.trim_end() } else { rest };
                let color = if hashes <= 2 { Color::Green } else { Color::Cyan };
                let style = Style::new().fg(color).add_modifier(Modifier::BOLD);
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
    let indent = &line[..line.len() - trimmed.len()];
    if let Some(body) = trimmed.strip_prefix("> ") {
        let mut spans = vec![Span::styled(format!("{indent}│ "), Style::new().fg(Color::Cyan))];
        spans.extend(render_inline(body, Style::new().fg(Color::Gray)));
        return Line::from(spans);
    }
    if ["- ", "* ", "+ "].iter().any(|marker| trimmed.starts_with(marker)) {
        let mut spans = vec![Span::styled(format!("{indent}• "), Style::new().fg(Color::Cyan))];
        spans.extend(render_inline(&trimmed[2..], Style::default()));
        return Line::from(spans);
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
        // Backslash escape for ASCII Markdown punctuation.
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            let next = bytes[i + 1];
            if matches!(
                next,
                b'\\' | b'*' | b'_' | b'`' | b'[' | b']' | b'(' | b')' | b'#' | b'-' | b'|'
            ) {
                plain.push(next as char);
                i += 2;
                continue;
            }
        }

        // Inline code: `...` or ``...`` (matching exact backtick run length).
        if bytes[i] == b'`' {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if let Some(end) = find_closing_backticks(bytes, i + ticks, ticks) {
                flush(&mut plain, &mut spans);
                let mut inner = &text[i + ticks..end];
                if inner.len() >= 2
                    && inner.starts_with(' ')
                    && inner.ends_with(' ')
                    && inner.bytes().any(|b| b != b' ')
                {
                    inner = &inner[1..inner.len() - 1];
                }
                let code_style = base.fg(CODE_COLOR);
                spans.push(Span::styled(inner.to_string(), code_style));
                i = end + ticks;
                continue;
            }
            plain.push_str(&text[i..i + ticks]);
            i += ticks;
            continue;
        }

        // Link: [label](url) — skip code indexing like `arr[0](x)`.
        // `file://` links render only the styled label (matching Claude Code).
        if bytes[i] == b'[' && is_word_boundary_before(text, i) {
            if let Some((label, url, next_i)) = parse_link(text, i) {
                flush(&mut plain, &mut spans);
                let link_style = base.fg(LINK_COLOR).add_modifier(Modifier::UNDERLINED);
                spans.push(Span::styled(label.to_string(), link_style));
                if !url.is_empty() && !url.starts_with("file://") {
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

fn find_closing_backticks(bytes: &[u8], mut j: usize, want: usize) -> Option<usize> {
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let start = j;
            while j < bytes.len() && bytes[j] == b'`' {
                j += 1;
            }
            if j - start == want {
                return Some(start);
            }
        } else {
            j += 1;
        }
    }
    None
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
#[path = "markdown_tests.rs"]
mod tests;
