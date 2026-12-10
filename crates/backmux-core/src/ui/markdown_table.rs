//! Box-drawn Markdown table rendering with column-width shrinking for narrow
//! terminals.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::input_wrap::{char_display_width, display_width};
use super::markdown::render_inline;

const RULE_COLOR: Color = Color::DarkGray;

/// Returns true when `line` looks like a pipe-delimited Markdown table row.
pub(super) fn is_table_candidate(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('|') && t.len() >= 2 && t[1..].contains('|')
}

/// Returns true when `line` is a Markdown table header separator (`| --- | --- |`).
pub(super) fn is_table_separator(line: &str) -> bool {
    let cells = split_table_cells(line);
    !cells.is_empty()
        && cells.iter().all(|c| {
            !c.is_empty()
                && c.contains('-')
                && c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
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

/// Renders a validated Markdown table (`raw[0]` header, `raw[1]` separator,
/// `raw[2..]` body rows) using box-drawing rules, shrinking widest columns
/// when needed to fit within `max_width` display columns.
pub(super) fn render_table(raw: &[String], max_width: usize) -> Vec<Line<'static>> {
    let header = split_table_cells(&raw[0]);
    let body: Vec<Vec<String>> = raw[2..].iter().map(|r| split_table_cells(r)).collect();
    let cols = header
        .len()
        .max(body.iter().map(Vec::len).max().unwrap_or(0));
    if cols == 0 {
        return Vec::new();
    }

    let mut widths = vec![1usize; cols];
    for (i, cell) in header.iter().enumerate() {
        widths[i] = widths[i].max(strip_inline_width(cell));
    }
    for row in &body {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(strip_inline_width(cell));
        }
    }
    // Shrink widest columns when the table would overflow `max_width` so box
    // rules never wrap into broken fragments on narrow terminals.
    let chrome = cols * 3 + 1;
    let content_budget = max_width.saturating_sub(chrome).max(cols);
    while widths.iter().sum::<usize>() > content_budget {
        if let Some((idx, &max_w)) = widths.iter().enumerate().max_by_key(|&(_, w)| *w) {
            if max_w <= 1 {
                break;
            }
            widths[idx] -= 1;
        } else {
            break;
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
            let cell_spans = fit_cell_spans(render_inline(cell, base), w, base);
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

fn fit_cell_spans(spans: Vec<Span<'static>>, max_w: usize, base: Style) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|s| display_width(&s.content)).sum();
    if total <= max_w {
        return spans;
    }
    let plain: String = spans.iter().map(|s| s.content.as_ref()).collect();
    if max_w <= 1 {
        return vec![Span::styled("…".to_string(), base)];
    }
    let limit = max_w - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in plain.chars() {
        let cw = char_display_width(ch);
        if used + cw > limit {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    vec![Span::styled(out, base)]
}

fn strip_inline_width(text: &str) -> usize {
    render_inline(text, Style::default())
        .iter()
        .map(|s| display_width(&s.content))
        .sum()
}
