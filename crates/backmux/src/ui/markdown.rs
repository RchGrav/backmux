//! Streaming-safe Markdown renderer for agent transcript lines.
//!
//! Renders headings, inline bold/italic/strikethrough/code/links, shaded and
//! syntax-highlighted fenced code blocks, task/ordered/unordered lists, nested
//! blockquotes, and box-drawn tables into styled `ratatui::text::Line`s.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

pub use super::markdown_inline::render_inline;
use super::markdown_inline::{CODE_COLOR, RULE_COLOR};
use super::markdown_table::{is_table_candidate, is_table_separator, StreamingTable};

/// Shaded surface and left accent bar for fenced code blocks.
pub const CODE_BLOCK_BG: Color = Color::Rgb(26, 30, 40);
const CODE_GUTTER_BG: Color = Color::Rgb(58, 92, 144);
const CODE_KW_COLOR: Color = Color::Rgb(192, 152, 248);
const CODE_STR_COLOR: Color = Color::Rgb(226, 184, 118);
const CODE_COMMENT_COLOR: Color = Color::Rgb(118, 146, 134);
const CODE_NUM_COLOR: Color = Color::Rgb(240, 162, 128);

/// Stateful line-by-line Markdown renderer for one streaming agent message.
#[derive(Debug)]
pub struct MarkdownStream {
    in_code: bool,
    fence_char: char,
    fence_len: usize,
    code_lang: String,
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
            code_lang: String::new(),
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
                self.code_lang.clear();
                return Vec::new();
            }
            return vec![render_code_line(line, &self.code_lang)];
        }

        if let Some((ch, len, lang)) = parse_opening_fence(line) {
            let out = self.flush_table();
            self.in_code = true;
            self.fence_char = ch;
            self.fence_len = len;
            self.code_lang = lang;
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
        self.code_lang.clear();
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
            if is_partial_fence_prefix(partial, self.fence_char) {
                return Line::from("").style(Style::default().bg(CODE_BLOCK_BG));
            }
            render_code_line(partial, &self.code_lang)
        } else if is_partial_fence_prefix(partial, '`') || is_partial_fence_prefix(partial, '~') {
            Line::from("")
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

fn is_partial_fence_prefix(line: &str, ch: char) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 || trimmed.is_empty() {
        return false;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    count >= 3 && (trimmed[count..].trim().is_empty() || !trimmed[count..].contains(ch))
}

fn parse_opening_fence(line: &str) -> Option<(char, usize, String)> {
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
    let rest = &trimmed[len..];
    if first == '`' && rest.contains('`') {
        return None;
    }
    let lang = rest
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    Some((first, len, lang))
}

fn is_closing_fence(line: &str, ch: char, min_len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let len = trimmed.chars().take_while(|&c| c == ch).count();
    len >= min_len && trimmed[len..].trim().is_empty()
}

fn is_keyword(tok: &str) -> bool {
    matches!(
        tok,
        "fn" | "let" | "mut" | "pub" | "use" | "mod" | "struct" | "enum" | "impl" | "trait"
            | "match" | "if" | "else" | "for" | "while" | "loop" | "return" | "break"
            | "continue" | "const" | "static" | "async" | "await" | "where" | "type"
            | "def" | "class" | "import" | "from" | "as" | "with" | "try" | "except"
            | "finally" | "raise" | "yield" | "lambda" | "None" | "True" | "False"
            | "int" | "void" | "char" | "bool" | "size_t" | "switch" | "case" | "default"
            | "sizeof" | "typedef" | "function" | "var" | "export" | "interface" | "null"
            | "true" | "false" | "then" | "fi" | "do" | "done" | "elif" | "esac"
    )
}

fn render_code_line(line: &str, lang: &str) -> Line<'static> {
    let row_bg = Style::default().bg(CODE_BLOCK_BG);
    let base_code = Style::default().fg(CODE_COLOR).bg(CODE_BLOCK_BG);
    let mut spans = vec![
        Span::styled(" ", Style::default().bg(CODE_GUTTER_BG)),
        Span::styled(" ", row_bg),
    ];
    if line.is_empty() {
        return Line::from(spans).style(row_bg);
    }
    if matches!(lang, "text" | "plain" | "txt" | "diff") {
        let st = if lang == "diff" && line.starts_with('+') {
            Style::default().fg(Color::Green).bg(CODE_BLOCK_BG)
        } else if lang == "diff" && line.starts_with('-') {
            Style::default().fg(Color::Red).bg(CODE_BLOCK_BG)
        } else {
            base_code
        };
        spans.push(Span::styled(line.to_string(), st));
        return Line::from(spans).style(row_bg);
    }

    let hash_comments = !matches!(lang, "c" | "cpp" | "h" | "rs" | "rust" | "js" | "ts" | "java" | "go");
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut plain = String::new();
    let flush = |plain: &mut String, out: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            out.push(Span::styled(std::mem::take(plain), base_code));
        }
    };

    while i < bytes.len() {
        if (bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/'))
            || (hash_comments && bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b' '))
        {
            flush(&mut plain, &mut spans);
            spans.push(Span::styled(
                line[i..].to_string(),
                Style::default().fg(CODE_COMMENT_COLOR).bg(CODE_BLOCK_BG),
            ));
            break;
        }
        if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            let mut j = i + 1;
            while j < bytes.len() {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                    continue;
                }
                if bytes[j] == q {
                    j += 1;
                    break;
                }
                j += 1;
            }
            flush(&mut plain, &mut spans);
            spans.push(Span::styled(
                line[i..j].to_string(),
                Style::default().fg(CODE_STR_COLOR).bg(CODE_BLOCK_BG),
            ));
            i = j;
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
                j += 1;
            }
            let tok = &line[i..j];
            if is_keyword(tok) {
                flush(&mut plain, &mut spans);
                spans.push(Span::styled(
                    tok.to_string(),
                    Style::default()
                        .fg(CODE_KW_COLOR)
                        .bg(CODE_BLOCK_BG)
                        .add_modifier(Modifier::BOLD),
                ));
            } else {
                plain.push_str(tok);
            }
            i = j;
            continue;
        }
        if bytes[i].is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let mut j = i + 1;
            while j < bytes.len() && (bytes[j].is_ascii_hexdigit() || matches!(bytes[j], b'x' | b'_' | b'.')) {
                j += 1;
            }
            flush(&mut plain, &mut spans);
            spans.push(Span::styled(
                line[i..j].to_string(),
                Style::default().fg(CODE_NUM_COLOR).bg(CODE_BLOCK_BG),
            ));
            i = j;
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        plain.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut plain, &mut spans);
    Line::from(spans).style(row_bg)
}

fn parse_ordered_marker(trimmed: &str) -> Option<(&str, &str)> {
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > 4 {
        return None;
    }
    let rest = &trimmed[digits..];
    if (rest.starts_with(". ") || rest.starts_with(") ")) && rest.len() >= 2 {
        Some((&trimmed[..digits + 2], &trimmed[digits + 2..]))
    } else {
        None
    }
}

fn render_block_line(line: &str, max_width: usize) -> Line<'static> {
    if line.trim().is_empty() {
        return Line::from("");
    }
    let trimmed = line.trim_start_matches(' ');
    let indent_len = line.len() - trimmed.len();
    if indent_len <= 3 {
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let rest = &trimmed[hashes..];
            if rest.is_empty() || rest.starts_with(' ') {
                let rest = rest.trim();
                let stem = rest.trim_end_matches('#');
                let heading = if stem.ends_with(' ') { stem.trim_end() } else { rest };
                let style = match hashes {
                    1 => Style::new()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                    2 => Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
                    3 => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                    _ => Style::new().fg(Color::LightBlue).add_modifier(Modifier::BOLD),
                };
                return Line::from(render_inline(heading, style));
            }
        }
    }
    let t = line.trim();
    if t.len() >= 3
        && (t.chars().all(|c| c == '-' || c == ' ') && t.chars().filter(|&c| c == '-').count() >= 3
            || t.chars().all(|c| c == '*' || c == ' ')
                && t.chars().filter(|&c| c == '*').count() >= 3
            || t.chars().all(|c| c == '_' || c == ' ')
                && t.chars().filter(|&c| c == '_').count() >= 3)
    {
        return Line::from(Span::styled(
            "─".repeat(max_width.clamp(16, 96)),
            Style::default().fg(RULE_COLOR),
        ));
    }
    let indent = &line[..indent_len];
    if trimmed.starts_with('>') {
        let mut cur = trimmed;
        let mut depth = 0usize;
        while let Some(after) = cur.strip_prefix('>') {
            depth += 1;
            cur = after.strip_prefix(' ').unwrap_or(after);
            let next_trim = cur.trim_start_matches(' ');
            if next_trim.starts_with('>') {
                cur = next_trim;
            } else {
                break;
            }
        }
        let bars = "│ ".repeat(depth);
        let mut spans = vec![Span::styled(
            format!("{indent}{bars}"),
            Style::new().fg(Color::Cyan),
        )];
        spans.extend(render_inline(cur, Style::new().fg(Color::Gray)));
        return Line::from(spans);
    }
    if ["- ", "* ", "+ "].iter().any(|marker| trimmed.starts_with(marker)) {
        let after = &trimmed[2..];
        if let Some(task) = after.strip_prefix("[ ] ") {
            let mut spans = vec![Span::styled(format!("{indent}☐ "), Style::new().fg(Color::Cyan))];
            spans.extend(render_inline(task, Style::default()));
            return Line::from(spans);
        }
        if let Some(task) = after.strip_prefix("[x] ").or_else(|| after.strip_prefix("[X] ")) {
            let mut spans = vec![Span::styled(
                format!("{indent}☑ "),
                Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
            )];
            spans.extend(render_inline(task, Style::default()));
            return Line::from(spans);
        }
        let bullet = if indent_len <= 2 {
            "•"
        } else if indent_len <= 5 {
            "◦"
        } else {
            "▪"
        };
        let mut spans = vec![Span::styled(
            format!("{indent}{bullet} "),
            Style::new().fg(Color::Cyan),
        )];
        spans.extend(render_inline(after, Style::default()));
        return Line::from(spans);
    }
    if let Some((marker, body)) = parse_ordered_marker(trimmed) {
        let mut spans = vec![Span::styled(
            format!("{indent}{marker}"),
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )];
        spans.extend(render_inline(body, Style::default()));
        return Line::from(spans);
    }
    Line::from(render_inline(line, Style::default()))
}

#[cfg(test)]
#[path = "markdown_tests.rs"]
mod tests;
