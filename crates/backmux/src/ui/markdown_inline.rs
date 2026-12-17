//! Inline Markdown span parser (`***bold italic***`, `**bold**`, `*italic*`,
//! `_italic_`, `~~strike~~`, `` `code` ``, `[label](url)`, `![alt](url)`, and
//! bare `https://` URLs) with code-pill background tinting.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

pub(crate) const CODE_COLOR: Color = Color::LightBlue;
pub(crate) const INLINE_CODE_BG: Color = Color::Rgb(38, 44, 58);
pub(crate) const LINK_COLOR: Color = Color::Cyan;
pub(crate) const RULE_COLOR: Color = Color::DarkGray;

/// Parses inline Markdown spans into styled `ratatui::text::Span`s.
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
                b'\\' | b'*' | b'_' | b'`' | b'[' | b']' | b'(' | b')' | b'#' | b'-' | b'|' | b'~' | b'!'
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
                let code_style = base.fg(CODE_COLOR).bg(INLINE_CODE_BG);
                spans.push(Span::styled(inner.to_string(), code_style));
                i = end + ticks;
                continue;
            }
            plain.push_str(&text[i..i + ticks]);
            i += ticks;
            continue;
        }

        // Image: ![alt](url) -> styled `[image: alt]` badge.
        if bytes[i] == b'!' && bytes.get(i + 1) == Some(&b'[') {
            if let Some((alt, url, next_i)) = parse_link(text, i + 1, true) {
                flush(&mut plain, &mut spans);
                let label = if alt.is_empty() {
                    "[image]".to_string()
                } else {
                    format!("[image: {alt}]")
                };
                spans.push(Span::styled(label, base.fg(LINK_COLOR)));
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

        // Link: [label](url) — skip code indexing like `arr[0](x)`.
        if bytes[i] == b'[' && is_word_boundary_before(text, i) {
            if let Some((label, url, next_i)) = parse_link(text, i, false) {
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

        // Bare URL autolink: https://... or http://... at word boundary.
        if (text[i..].starts_with("https://") || text[i..].starts_with("http://"))
            && is_word_boundary_before(text, i)
        {
            let rest = &text[i..];
            let raw_len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`'))
                .unwrap_or(rest.len());
            let mut url = &rest[..raw_len];
            while let Some(last) = url.chars().next_back() {
                if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
                    url = &url[..url.len() - last.len_utf8()];
                } else if last == ')' && url.matches(')').count() > url.matches('(').count() {
                    url = &url[..url.len() - 1];
                } else {
                    break;
                }
            }
            if url.len() > "https://".len() {
                flush(&mut plain, &mut spans);
                let link_style = base.fg(LINK_COLOR).add_modifier(Modifier::UNDERLINED);
                spans.push(Span::styled(url.to_string(), link_style));
                i += url.len();
                continue;
            }
        }

        // Strikethrough: ~~...~~
        if bytes[i] == b'~'
            && i + 2 < bytes.len()
            && bytes[i + 1] == b'~'
            && bytes[i + 2] != b'~'
            && bytes[i + 2] != b' '
        {
            if let Some(end) = find_closing_double_tilde(text, i + 2) {
                flush(&mut plain, &mut spans);
                let strike_style = base.add_modifier(Modifier::CROSSED_OUT);
                spans.extend(render_inline(&text[i + 2..end], strike_style));
                i = end + 2;
                continue;
            }
        }

        // Bold + Italic: ***...***
        if bytes[i] == b'*'
            && i + 3 < bytes.len()
            && bytes[i + 1] == b'*'
            && bytes[i + 2] == b'*'
            && bytes[i + 3] != b'*'
            && bytes[i + 3] != b' '
        {
            if let Some(end) = find_closing_triple_star(text, i + 3) {
                flush(&mut plain, &mut spans);
                let bi_style = base.add_modifier(Modifier::BOLD | Modifier::ITALIC);
                spans.extend(render_inline(&text[i + 3..end], bi_style));
                i = end + 3;
                continue;
            }
        }

        // Bold: **...** (supports nested *italic* closing right before **).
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

        // Italic: *...*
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

        // Underscore runs: keep `__` (`__init__.py`, `__main__`) intact,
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

fn parse_link(text: &str, start: usize, allow_empty_label: bool) -> Option<(&str, &str, usize)> {
    let close_bracket = start + 1 + text[start + 1..].find(']')?;
    let after = close_bracket + 1;
    let bytes = text.as_bytes();
    if bytes.get(after) != Some(&b'(') {
        return None;
    }
    // Match balanced parentheses inside URLs (such as Wikipedia or Rust doc URLs).
    let mut depth = 1usize;
    let mut j = after + 1;
    let mut close_paren = None;
    while j < bytes.len() {
        match bytes[j] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    close_paren = Some(j);
                    break;
                }
            }
            b' ' | b'\t' => return None,
            _ => {}
        }
        j += 1;
    }
    let close_paren = close_paren?;
    let label = &text[start + 1..close_bracket];
    let url = &text[after + 1..close_paren];
    let looks_like_url = url.contains("://")
        || url.contains('/')
        || url.contains('.')
        || url.starts_with('#')
        || url.starts_with("mailto:");
    if (!allow_empty_label && label.is_empty()) || !looks_like_url {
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
    let mut j = from;
    while j + 1 < bytes.len() {
        if bytes[j] == b'*' && bytes[j + 1] == b'*' && j > from && bytes[j - 1] != b' ' {
            // If there is a run of 3 stars `***` at the end (nested italic closing right before bold),
            // let the first `*` close the inner italic and the trailing `**` close this bold!
            if bytes.get(j + 2) == Some(&b'*') && bytes.get(j + 3) != Some(&b'*') {
                return Some(j + 1);
            }
            if bytes[j - 1] != b'*' && bytes.get(j + 2) != Some(&b'*') {
                return Some(j);
            }
        }
        j += 1;
    }
    None
}

fn find_closing_triple_star(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len().saturating_sub(2)).find(|&j| {
        bytes[j] == b'*'
            && bytes[j + 1] == b'*'
            && bytes[j + 2] == b'*'
            && j > from
            && bytes[j - 1] != b' '
            && bytes[j - 1] != b'*'
            && bytes.get(j + 3) != Some(&b'*')
    })
}

fn find_closing_double_tilde(text: &str, from: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    (from..bytes.len().saturating_sub(1)).find(|&j| {
        bytes[j] == b'~'
            && bytes[j + 1] == b'~'
            && j > from
            && bytes[j - 1] != b' '
            && bytes[j - 1] != b'~'
            && bytes.get(j + 2) != Some(&b'~')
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
