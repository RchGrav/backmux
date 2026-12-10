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

/// Narrowest pane that shows the list beside the diff.
pub const SIDE_BY_SIDE: u16 = 100;
/// Most rows the list takes when it is above the diff.
const STACKED_LIST_ROWS: usize = 6;

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// Rows the panel needs at `width` to show every file and the longest diff
/// whole: the title, the list, and the diff.
pub fn diff_panel_rows(diffs: &SessionDiffs, width: u16) -> usize {
    let files = diffs.files();
    let longest = files.iter().map(|f| f.diff.rows()).max().unwrap_or(0);
    if width >= SIDE_BY_SIDE {
        1 + files.len().max(longest)
    } else {
        1 + files.len().min(STACKED_LIST_ROWS) + 1 + longest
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
        (Rect { width: w - 1, ..body }, Rect { x: area.x + w + 2, width: area.width.saturating_sub(w + 2), ..body })
    } else {
        let rows = (files.len().min(STACKED_LIST_ROWS) as u16).min(body.height.saturating_sub(2) / 2).max(1);
        let rule = Rect { y: body.y + rows, height: 1, ..body };
        frame.render_widget(Paragraph::new(Span::styled("─".repeat(area.width as usize), dim())), rule);
        let rest = body.height.saturating_sub(rows + 1);
        (Rect { height: rows, ..body }, Rect { y: rule.y + 1, height: rest, ..body })
    };
    let file = &files[selected];
    let page = diff.height as usize;
    panel.set_page(page);
    let scroll = panel.scroll().min(file.diff.rows().saturating_sub(page));
    frame.render_widget(Paragraph::new(title_line(diffs, file, scroll, page)), Rect { height: 1, ..area });
    frame.render_widget(Paragraph::new(list_lines(files, selected, panel.focus(), list)), list);
    let rows: Vec<Line> = diff_lines(&file.diff).into_iter().skip(scroll).take(page).collect();
    frame.render_widget(Paragraph::new(rows), diff);
}

/// "Diff · 2 files · +5 −2", the rows shown, and the keys.
fn title_line(diffs: &SessionDiffs, file: &ChangedFile, scroll: usize, page: usize) -> Line<'static> {
    let files = diffs.files();
    let added: usize = files.iter().map(|f| f.diff.added).sum();
    let removed: usize = files.iter().map(|f| f.diff.removed).sum();
    let noun = if files.len() == 1 { "file" } else { "files" };
    let total = file.diff.rows();
    let shown = if total > page { format!(" · rows {}-{} of {total}", scroll + 1, (scroll + page).min(total)) } else { String::new() };
    Line::from(vec![
        Span::styled(format!("Diff · {} {noun} · ", files.len()), Style::default().add_modifier(Modifier::BOLD)),
        Span::styled(format!("+{added}"), Style::default().fg(Color::Green)),
        Span::raw(" "),
        Span::styled(format!("−{removed}"), Style::default().fg(Color::Red)),
        Span::styled(format!("{shown} · Tab list/diff · n/p hunk · Esc close"), dim()),
    ])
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
                name = name.add_modifier(if focus == Focus::List { Modifier::REVERSED } else { Modifier::BOLD });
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

/// Every row of a file's diff: each hunk's header dimmed, then its lines
/// with the old and new line numbers, added lines green with "+", removed
/// lines red with "−".
pub fn diff_lines(diff: &FileDiff) -> Vec<Line<'static>> {
    let biggest = diff.hunks.iter().map(|h| (h.old_start + h.old_len).max(h.new_start + h.new_len)).max().unwrap_or(0);
    let w = biggest.to_string().len();
    let num = |n: Option<usize>| n.map_or_else(|| " ".repeat(w), |n| format!("{n:>w$}"));
    let mut out = Vec::with_capacity(diff.rows());
    for hunk in &diff.hunks {
        out.push(Line::from(Span::styled(hunk.header(), dim())));
        for l in &hunk.lines {
            let (sign, style) = match l.kind {
                LineKind::Context => (" ", Style::default()),
                LineKind::Added => ("+", Style::default().fg(Color::Green)),
                LineKind::Removed => ("−", Style::default().fg(Color::Red)),
            };
            out.push(Line::from(vec![
                Span::styled(format!("{} {} ", num(l.old), num(l.new)), dim()),
                Span::styled(
                    format!("{sign} {}", super::format_ui::sanitize_agent_text(&l.text)),
                    style,
                ),
            ]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
        t.draw(|f| render_diff_panel(f, f.area(), &p, &d)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..height).map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>().trim_end().to_string()).collect()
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
    fn long_paths_are_cut_from_the_left() {
        assert_eq!(cut_left("src/ui/diff.rs", 8), "…diff.rs");
        assert_eq!(cut_left("a.rs", 8), "a.rs");
    }
}
