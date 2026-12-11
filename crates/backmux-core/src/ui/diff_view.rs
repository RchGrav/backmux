//! Drawing the diff panel in the live area above the input: a title row,
//! then the file list beside the selected file's diff on a pane at least
//! `SIDE_BY_SIDE` columns wide, or the list above the diff on a narrower
//! pane.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::diff::{FileDiff, LineKind};
use super::diff_files::{ChangedFile, SessionDiffs};
use super::diff_panel::{DiffPanel, Focus};
use super::input_wrap::{char_display_width, display_width};

/// Narrowest pane that shows the list beside the diff.
pub const SIDE_BY_SIDE: u16 = 100;
/// Most rows the list takes when it is above the diff.
const STACKED_LIST_ROWS: usize = 6;

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// Visual layout metrics for a file diff at a given width and wrap setting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLayout {
    pub total_rows: usize,
    pub hunk_rows: Vec<usize>,
    pub max_h_scroll: usize,
}

/// Computes visual row count, hunk header visual rows, and max horizontal
/// scroll offset for `diff` at `width` (0 means unbounded / logical rows).
pub fn diff_visual_layout(diff: &FileDiff, width: u16, wrap: bool) -> DiffLayout {
    let w = line_num_width(diff);
    let prefix_w = 2 * w + 4;
    let mut total_rows = 0usize;
    let mut hunk_rows = Vec::with_capacity(diff.hunks.len());
    let mut max_h_scroll = 0usize;
    let width_usize = usize::from(width);
    let text_w = width_usize.saturating_sub(prefix_w).max(1);

    for hunk in &diff.hunks {
        hunk_rows.push(total_rows);
        if wrap && width_usize > 0 {
            total_rows += wrap_text_chunks(&hunk.header(), width_usize).len();
        } else {
            total_rows += 1;
        }
        for l in &hunk.lines {
            let clean = super::format_ui::sanitize_agent_text(&l.text);
            if wrap && width_usize > 0 {
                total_rows += wrap_text_chunks(&clean, text_w).len();
            } else {
                total_rows += 1;
                let line_w = display_width(&clean);
                let overflow = if width_usize > 0 {
                    line_w.saturating_sub(text_w)
                } else {
                    line_w
                };
                max_h_scroll = max_h_scroll.max(overflow);
            }
        }
    }
    DiffLayout { total_rows, hunk_rows, max_h_scroll }
}

/// Rows the panel needs at `width` to show every file and the longest diff
/// whole: the title, the list, and the diff.
pub fn diff_panel_rows(diffs: &SessionDiffs, width: u16) -> usize {
    diff_panel_rows_for(diffs, width, true)
}

/// Rows the panel needs at `width` for the given `wrap` setting.
pub fn diff_panel_rows_for(diffs: &SessionDiffs, width: u16, wrap: bool) -> usize {
    let files = diffs.files();
    let diff_w = estimated_diff_width(files, width);
    let longest = files
        .iter()
        .map(|f| diff_visual_layout(&f.diff, diff_w, wrap).total_rows)
        .max()
        .unwrap_or(0);
    if width >= SIDE_BY_SIDE {
        1 + files.len().max(longest)
    } else {
        1 + files.len().min(STACKED_LIST_ROWS) + 1 + longest
    }
}

fn estimated_diff_width(files: &[ChangedFile], width: u16) -> u16 {
    if width >= SIDE_BY_SIDE {
        let want = files.iter().map(list_width).max().unwrap_or(0) + 2;
        let w = (want as u16).clamp(24, width * 2 / 5);
        width.saturating_sub(w + 2)
    } else {
        width
    }
}

/// Draws the panel into `area`.
pub fn render_diff_panel(frame: &mut Frame<'_>, area: Rect, panel: &DiffPanel, diffs: &SessionDiffs) {
    let files = diffs.files();
    if area.height < 3 || files.is_empty() {
        return;
    }
    let selected = panel.selected().min(files.len() - 1);
    let body = Rect { y: area.y + 1, height: area.height - 1, ..area };
    let (list, diff) = if area.width >= SIDE_BY_SIDE {
        let want = files.iter().map(list_width).max().unwrap_or(0) + 2;
        let w = (want as u16).clamp(24, area.width * 2 / 5);
        let sep = Rect { x: area.x + w, width: 1, ..body };
        let bar: Vec<Line> = (0..sep.height).map(|_| Line::from(Span::styled("│", dim()))).collect();
        frame.render_widget(Paragraph::new(bar), sep);
        (
            Rect { width: w - 1, ..body },
            Rect { x: area.x + w + 2, width: area.width.saturating_sub(w + 2), ..body },
        )
    } else {
        let rows = (files.len().min(STACKED_LIST_ROWS) as u16)
            .min(body.height.saturating_sub(2) / 2)
            .max(1);
        let rule = Rect { y: body.y + rows, height: 1, ..body };
        frame.render_widget(
            Paragraph::new(Span::styled("─".repeat(area.width as usize), dim())),
            rule,
        );
        let rest = body.height.saturating_sub(rows + 1);
        (Rect { height: rows, ..body }, Rect { y: rule.y + 1, height: rest, ..body })
    };
    let file = &files[selected];
    let page = usize::from(diff.height);
    let need_bar = diff.width >= 2
        && diff_visual_layout(&file.diff, diff.width, panel.wrap()).total_rows > page;
    let content_w = if need_bar { diff.width - 1 } else { diff.width };
    panel.set_layout(list, diff, content_w);

    let all_rows = diff_visual_lines(&file.diff, content_w, panel.wrap(), panel.h_scroll());
    let total = all_rows.len();
    let scroll = panel.scroll().min(total.saturating_sub(page));

    frame.render_widget(
        Paragraph::new(title_line(diffs, scroll, page, total, panel.wrap(), panel.h_scroll())),
        Rect { height: 1, ..area },
    );
    frame.render_widget(Paragraph::new(list_lines(files, selected, panel.focus(), list)), list);
    let content_area = Rect { width: content_w, ..diff };
    let rows: Vec<Line> = all_rows.into_iter().skip(scroll).take(page).collect();
    frame.render_widget(Paragraph::new(rows), content_area);
    if need_bar {
        let bar_area = Rect { x: diff.x + content_w, width: 1, ..diff };
        frame.render_widget(Paragraph::new(scrollbar_lines(page, scroll, total)), bar_area);
    }
}

/// "Diff · 2 files · +5 −2", visible line range/percentage, and controls.
fn title_line(
    diffs: &SessionDiffs,
    scroll: usize,
    page: usize,
    total: usize,
    wrap: bool,
    h_scroll: usize,
) -> Line<'static> {
    let files = diffs.files();
    let added: usize = files.iter().map(|f| f.diff.added).sum();
    let removed: usize = files.iter().map(|f| f.diff.removed).sum();
    let noun = if files.len() == 1 { "file" } else { "files" };
    let shown = if total > page {
        let max_scroll = total.saturating_sub(page);
        let pct = if max_scroll == 0 { 100 } else { (scroll * 100) / max_scroll };
        format!(" · lines {}-{} of {total} ({pct}%)", scroll + 1, (scroll + page).min(total))
    } else if total > 0 {
        format!(" · {total} lines")
    } else {
        String::new()
    };
    let wrap_hint = if wrap { "w wrap:on" } else { "w wrap:off · ←/→ pan" };
    let h_hint = if !wrap && h_scroll > 0 { format!(" · col +{h_scroll}") } else { String::new() };
    let tab_hint = if files.len() > 1 { " · Tab/Enter" } else { "" };
    Line::from(vec![
        Span::styled(
            format!("Diff · {} {noun} · ", files.len()),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("+{added}"), Style::default().fg(Color::Green)),
        Span::raw(" "),
        Span::styled(format!("−{removed}"), Style::default().fg(Color::Red)),
        Span::styled(
            format!("{shown}{h_hint} · ↑/↓ or wheel · g/G · {wrap_hint}{tab_hint} · Esc close"),
            dim(),
        ),
    ])
}

fn scrollbar_lines(height: usize, scroll: usize, total: usize) -> Vec<Line<'static>> {
    if height == 0 || total <= height {
        return Vec::new();
    }
    let thumb_len = ((height * height) / total).clamp(1, height);
    let max_scroll = total.saturating_sub(height);
    let max_pos = height.saturating_sub(thumb_len);
    let thumb_pos = if max_scroll == 0 {
        0
    } else {
        (scroll * max_pos + max_scroll / 2) / max_scroll
    };
    (0..height)
        .map(|y| {
            if y >= thumb_pos && y < thumb_pos + thumb_len {
                Line::from(Span::styled("┃", Style::default().fg(Color::Gray)))
            } else {
                Line::from(Span::styled("│", dim()))
            }
        })
        .collect()
}

fn counts(f: &ChangedFile) -> String {
    format!("+{} −{}", f.diff.added, f.diff.removed)
}

fn list_width(f: &ChangedFile) -> usize {
    2 + f.path.chars().count() + 2 + counts(f).chars().count()
}

/// One row per file: marker, path (cut from the left), and the counts.
fn list_lines(files: &[ChangedFile], selected: usize, focus: Focus, area: Rect) -> Vec<Line<'static>> {
    let rows = area.height.max(1) as usize;
    let top = selected.saturating_sub(rows - 1);
    files
        .iter()
        .enumerate()
        .skip(top)
        .take(rows)
        .map(|(i, f)| {
            let on = i == selected;
            let room = (area.width as usize).saturating_sub(2 + 2 + counts(f).chars().count());
            let path = cut_left(&f.path, room);
            let pad = room.saturating_sub(path.chars().count());
            let mut name = Style::default();
            if on {
                name = name.add_modifier(if focus == Focus::List {
                    Modifier::REVERSED
                } else {
                    Modifier::BOLD
                });
            }
            Line::from(vec![
                Span::raw(if on { "▸ " } else { "  " }),
                Span::styled(path, name),
                Span::raw(" ".repeat(pad + 2)),
                Span::styled(format!("+{}", f.diff.added), Style::default().fg(Color::Green)),
                Span::raw(" "),
                Span::styled(format!("−{}", f.diff.removed), Style::default().fg(Color::Red)),
            ])
        })
        .collect()
}

/// `text` cut to its last `max` characters, with "…" in front when cut.
fn cut_left(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let keep: String = text.chars().skip(n + 1 - max.max(1)).collect();
    format!("…{keep}")
}

fn line_num_width(diff: &FileDiff) -> usize {
    let biggest = diff
        .hunks
        .iter()
        .map(|h| (h.old_start + h.old_len).max(h.new_start + h.new_len))
        .max()
        .unwrap_or(0);
    biggest.to_string().len()
}

/// Every logical row of a file's diff (unwrapped).
pub fn diff_lines(diff: &FileDiff) -> Vec<Line<'static>> {
    diff_visual_lines(diff, 0, false, 0)
}

/// Every visual row of a file's diff: hunk headers dimmed, lines with old/new
/// line numbers, added green "+", removed red "−". Soft-wraps at `width` when
/// `wrap` is true and `width > 0`; otherwise horizontally scrolls by `h_scroll`.
pub fn diff_visual_lines(diff: &FileDiff, width: u16, wrap: bool, h_scroll: usize) -> Vec<Line<'static>> {
    let w = line_num_width(diff);
    let prefix_w = 2 * w + 4;
    let blank_gutter = " ".repeat(2 * w + 2);
    let num = |n: Option<usize>| n.map_or_else(|| " ".repeat(w), |n| format!("{n:>w$}"));
    let width_usize = usize::from(width);
    let text_w = width_usize.saturating_sub(prefix_w).max(1);
    let mut out = Vec::with_capacity(diff.rows());

    for hunk in &diff.hunks {
        let header = hunk.header();
        if wrap && width_usize > 0 {
            for chunk in wrap_text_chunks(&header, width_usize) {
                out.push(Line::from(Span::styled(chunk.to_string(), dim())));
            }
        } else {
            out.push(Line::from(Span::styled(header, dim())));
        }
        for l in &hunk.lines {
            let (sign, style) = match l.kind {
                LineKind::Context => (" ", Style::default()),
                LineKind::Added => ("+", Style::default().fg(Color::Green)),
                LineKind::Removed => ("−", Style::default().fg(Color::Red)),
            };
            let clean = super::format_ui::sanitize_agent_text(&l.text);
            let gutter = format!("{} {} ", num(l.old), num(l.new));
            if wrap && width_usize > 0 {
                for (idx, chunk) in wrap_text_chunks(&clean, text_w).into_iter().enumerate() {
                    if idx == 0 {
                        out.push(Line::from(vec![
                            Span::styled(gutter.clone(), dim()),
                            Span::styled(format!("{sign} {chunk}"), style),
                        ]));
                    } else {
                        out.push(Line::from(vec![
                            Span::styled(blank_gutter.clone(), dim()),
                            Span::styled(format!("  {chunk}"), style),
                        ]));
                    }
                }
            } else {
                let shown = slice_from_col(&clean, h_scroll);
                out.push(Line::from(vec![
                    Span::styled(gutter, dim()),
                    Span::styled(format!("{sign} {shown}"), style),
                ]));
            }
        }
    }
    out
}

/// Splits `text` into display-width-bounded slices, preferring spaces as break
/// points and falling back to char boundaries for long tokens.
fn wrap_text_chunks(text: &str, width: usize) -> Vec<&str> {
    let width = width.max(1);
    if text.is_empty() || display_width(text) <= width {
        return vec![text];
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < text.len() {
        let mut cur_w = 0usize;
        let mut last_space_end: Option<usize> = None;
        let mut split_at: Option<usize> = None;
        for (rel, ch) in text[start..].char_indices() {
            let abs = start + rel;
            let cw = char_display_width(ch);
            if cur_w > 0 && cur_w + cw > width {
                split_at = Some(last_space_end.unwrap_or(abs));
                break;
            }
            cur_w += cw;
            if ch == ' ' {
                last_space_end = Some(abs + ch.len_utf8());
            }
        }
        match split_at {
            Some(end) if end > start => {
                out.push(&text[start..end]);
                start = end;
            }
            Some(_) => {
                let next = text[start..]
                    .chars()
                    .next()
                    .map(|c| start + c.len_utf8())
                    .unwrap_or(text.len());
                out.push(&text[start..next]);
                start = next;
            }
            None => {
                out.push(&text[start..]);
                break;
            }
        }
    }
    out
}

/// Returns the tail of `text` starting at display column `skip_cols`.
fn slice_from_col(text: &str, skip_cols: usize) -> &str {
    if skip_cols == 0 {
        return text;
    }
    let mut col = 0usize;
    for (idx, ch) in text.char_indices() {
        if col >= skip_cols {
            return &text[idx..];
        }
        col += char_display_width(ch);
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use serde_json::json;

    fn screen(width: u16, height: u16) -> Vec<String> {
        let mut d = SessionDiffs::default();
        d.note(&json!({"content": [
            {"type": "diff", "path": "src/lib.rs", "oldText": "a\nb\nc\n", "newText": "a\nB\nc\nd\n"},
            {"type": "diff", "path": "notes.md", "newText": "new\n"}]}));
        let mut p = DiffPanel::default();
        p.open(&d);
        render_to_lines(width, height, &p, &d)
    }

    fn render_to_lines(width: u16, height: u16, p: &DiffPanel, d: &SessionDiffs) -> Vec<String> {
        let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
        t.draw(|f| render_diff_panel(f, f.area(), p, d)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string())
            .collect()
    }

    #[test]
    fn a_wide_pane_shows_the_list_beside_the_diff() {
        let rows = screen(100, 8);
        assert!(rows[0].starts_with("Diff · 2 files · +3 −1"), "{rows:?}");
        assert!(rows[1].starts_with("▸ src/lib.rs "), "{rows:?}");
        assert!(rows[1].contains(" +2 −1 │ @@ -1,3 +1,4 @@"), "{rows:?}");
        assert!(rows[2].starts_with("  notes.md "), "{rows:?}");
        assert!(rows[2].contains(" +1 −0 │ 1 1   a"), "{rows:?}");
        assert!(rows[3].ends_with("2   − b"), "{rows:?}");
        assert!(rows[4].ends_with("  2 + B"), "{rows:?}");
        assert!(rows[6].ends_with("  4 + d"), "{rows:?}");
    }

    #[test]
    fn a_narrow_pane_shows_the_list_above_the_diff() {
        let rows = screen(60, 10);
        assert!(rows[1].starts_with("▸ src/lib.rs"), "{rows:?}");
        assert!(rows[1].ends_with("+2 −1"), "{rows:?}");
        assert!(rows[3].starts_with("────"), "{rows:?}");
        assert_eq!(rows[4], "@@ -1,3 +1,4 @@");
        assert_eq!(rows[5], "1 1   a");
        assert_eq!(rows[6], "2   − b");
    }

    #[test]
    fn wrapped_160_line_markdown_scrolls_to_the_very_last_line() {
        let body: String = (1..=165)
            .map(|i| format!("Line {i}: this is a long markdown paragraph that wraps cleanly across narrow panes.\n"))
            .collect();
        let mut d = SessionDiffs::default();
        d.note(&json!({"content": [{"type": "diff", "path": "guide.md", "newText": body}]}));
        let mut p = DiffPanel::default();
        p.open(&d);
        // Initial draw records layout & wrapped width.
        let top = render_to_lines(80, 16, &p, &d);
        assert!(top[0].contains("lines 1-"), "{top:?}");
        assert!(top[0].contains("(0%)"), "{top:?}");

        // Jump to bottom with G and verify the very last line (165) is visible.
        p.key(KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE), &d);
        let bottom = render_to_lines(80, 16, &p, &d);
        assert!(bottom[0].contains("(100%)"), "{bottom:?}");
        assert!(
            bottom.iter().any(|r| r.contains("165") && r.contains("Line 165")),
            "last line 165 should be visible at bottom: {bottom:?}"
        );
    }

    #[test]
    fn long_paths_are_cut_from_the_left() {
        assert_eq!(cut_left("src/ui/diff.rs", 8), "…diff.rs");
        assert_eq!(cut_left("a.rs", 8), "a.rs");
    }
}
