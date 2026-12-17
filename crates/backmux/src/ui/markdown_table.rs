//! Streaming box-drawn Markdown table rendering with column-width shrinking
//! for narrow terminals.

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

/// Active streaming table whose column widths are locked once the header,
/// separator, and first body row (or end-of-table) are known.
#[derive(Debug)]
pub(super) struct StreamingTable {
    widths: Vec<usize>,
}

impl StreamingTable {
    /// Starts a streaming table from `header`, `sep`, and an optional first
    /// body row, returning `(table, initial_lines)` to emit immediately.
    pub(super) fn start(
        header_raw: &str,
        sep_raw: &str,
        first_body_raw: Option<&str>,
        max_width: usize,
    ) -> (Self, Vec<Line<'static>>) {
        let header = split_table_cells(header_raw);
        let sep = split_table_cells(sep_raw);
        let first_body = first_body_raw.map(split_table_cells);
        let cols = header
            .len()
            .max(sep.len())
            .max(first_body.as_ref().map_or(0, Vec::len));
        if cols == 0 {
            return (Self { widths: Vec::new() }, Vec::new());
        }

        let mut widths = vec![1usize; cols];
        for (i, cell) in header.iter().enumerate() {
            widths[i] = widths[i].max(strip_inline_width(cell));
        }
        for (i, cell) in sep.iter().enumerate() {
            widths[i] = widths[i].max(cell.chars().filter(|&c| c == '-').count());
        }
        if let Some(row) = &first_body {
            for (i, cell) in row.iter().enumerate() {
                widths[i] = widths[i].max(strip_inline_width(cell));
            }
        }
        let chrome = cols * 3 + 1;
        let content_budget = max_width.saturating_sub(chrome).max(cols);
        let mut total_w: usize = widths.iter().sum();
        for (i, w) in widths.iter_mut().enumerate() {
            if total_w >= content_budget {
                break;
            }
            let target = if i + 1 == cols {
                (*w + 8).min(40)
            } else {
                (*w + 6).min(16)
            };
            if target > *w {
                let add = (target - *w).min(content_budget - total_w);
                *w += add;
                total_w += add;
            }
        }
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

        let table = Self { widths };
        let mut out = Vec::with_capacity(4);
        out.push(table.rule("┌", "┬", "┐"));
        out.push(table.render_cells(
            &header,
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ));
        out.push(table.rule("├", "┼", "┤"));
        if let Some(row) = &first_body {
            out.push(table.render_cells(row, Style::default()));
        }
        (table, out)
    }

    /// Renders one subsequent body row immediately.
    pub(super) fn push_row(&self, raw: &str) -> Line<'static> {
        let cells = split_table_cells(raw);
        self.render_cells(&cells, Style::default())
    }

    /// Renders the closing bottom border rule.
    pub(super) fn finish(&self) -> Line<'static> {
        self.rule("└", "┴", "┘")
    }

    fn rule(&self, left: &str, mid: &str, right: &str) -> Line<'static> {
        let mut s = String::from(left);
        for (i, &w) in self.widths.iter().enumerate() {
            if i > 0 {
                s.push_str(mid);
            }
            s.push_str(&"─".repeat(w + 2));
        }
        s.push_str(right);
        Line::from(Span::styled(s, Style::default().fg(RULE_COLOR)))
    }

    fn render_cells(&self, cells: &[String], base: Style) -> Line<'static> {
        let rule_style = Style::default().fg(RULE_COLOR);
        let mut spans = vec![Span::styled("│", rule_style)];
        for (i, &w) in self.widths.iter().enumerate() {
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
    }
}

fn fit_cell_spans(spans: Vec<Span<'static>>, max_w: usize, base: Style) -> Vec<Span<'static>> {
    let total: usize = spans.iter().map(|s| display_width(&s.content)).sum();
    if total <= max_w {
        return spans;
    }
    if max_w <= 1 {
        return vec![Span::styled("…".to_string(), base)];
    }
    let limit = max_w - 1;
    let mut out = Vec::new();
    let mut used = 0usize;
    let mut last_style = base;
    for span in spans {
        last_style = span.style;
        let mut chunk = String::new();
        for ch in span.content.chars() {
            let cw = char_display_width(ch);
            if used + cw > limit {
                if !chunk.is_empty() {
                    out.push(Span::styled(chunk, span.style));
                }
                out.push(Span::styled("…".to_string(), last_style));
                return out;
            }
            chunk.push(ch);
            used += cw;
        }
        if !chunk.is_empty() {
            out.push(Span::styled(chunk, span.style));
        }
    }
    out.push(Span::styled("…".to_string(), last_style));
    out
}

fn strip_inline_width(text: &str) -> usize {
    render_inline(text, Style::default())
        .iter()
        .map(|s| display_width(&s.content))
        .sum()
}
