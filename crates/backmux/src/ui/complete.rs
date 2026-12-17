//! Inline `@` file and directory completion popup for the Backmux interface.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

const MAX_SCAN_ENTRIES: usize = 2000;
const MAX_VISIBLE_ITEMS: usize = 8;

/// Active `@` token location on the current input line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtToken {
    pub start_byte: usize,
    pub end_byte: usize,
    pub query: String,
}

/// Interactive state for the `@` file completion popup.
#[derive(Debug, Clone, Default)]
pub struct FileComplete {
    open: bool,
    dismissed_at: Option<(usize, usize)>, // (row, start_byte)
    token: Option<AtToken>,
    cached_entries: Option<Vec<String>>,
    matches: Vec<String>,
    selected: usize,
}

impl FileComplete {
    /// Creates a new closed file completion popup.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true while the completion popup is visible.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the currently matching relative paths.
    pub fn matches(&self) -> &[String] {
        &self.matches
    }

    /// Returns the currently highlighted relative path, if any.
    pub fn selected_path(&self) -> Option<&str> {
        self.matches.get(self.selected).map(String::as_str)
    }

    /// Returns `(start_byte, end_byte, selected_path)` for inserting the selection.
    pub fn accept_selection(&self) -> Option<(usize, usize, String)> {
        let token = self.token.as_ref()?;
        let path = self.selected_path()?.to_string();
        Some((token.start_byte, token.end_byte, path))
    }

    /// Closes the popup and suppresses reopen for the current `@` token.
    pub fn dismiss(&mut self, row: usize) {
        if let Some(tok) = &self.token {
            self.dismissed_at = Some((row, tok.start_byte));
        }
        self.open = false;
        self.matches.clear();
        self.selected = 0;
    }

    /// Closes the popup and clears cached directory entries.
    pub fn close(&mut self) {
        self.open = false;
        self.dismissed_at = None;
        self.token = None;
        self.cached_entries = None;
        self.matches.clear();
        self.selected = 0;
    }

    /// Moves selection up by one entry, wrapping to the bottom.
    pub fn select_prev(&mut self) {
        if self.matches.is_empty() {
            return;
        }
        if self.selected == 0 {
            self.selected = self.matches.len() - 1;
        } else {
            self.selected -= 1;
        }
    }

    /// Moves selection down by one entry, wrapping to the top.
    pub fn select_next(&mut self) {
        if self.matches.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.matches.len();
    }

    /// Synchronizes the completion popup with the active line and cursor byte column.
    pub fn sync_from_input(&mut self, row: usize, line: &str, col: usize, cwd: &Path) {
        let Some(tok) = find_at_token(line, col) else {
            self.close();
            return;
        };

        if self.dismissed_at == Some((row, tok.start_byte)) {
            self.token = Some(tok);
            self.open = false;
            return;
        }
        self.dismissed_at = None;

        let need_refilter = !self.open
            || self
                .token
                .as_ref()
                .is_none_or(|prev| prev.query != tok.query);

        if self.cached_entries.is_none() {
            self.cached_entries = Some(scan_workspace_paths(cwd, MAX_SCAN_ENTRIES));
        }

        self.open = true;
        self.token = Some(tok);
        if need_refilter {
            self.refilter();
        }
    }

    /// Returns how many terminal rows the popup needs (0 when closed).
    pub fn desired_height(&self, max_rows: u16) -> u16 {
        if !self.open || max_rows == 0 {
            return 0;
        }
        let item_rows = if self.matches.is_empty() {
            1
        } else {
            self.matches.len().min(MAX_VISIBLE_ITEMS)
        };
        // 1 header row + visible item rows
        ((item_rows + 1) as u16).min(max_rows)
    }

    fn refilter(&mut self) {
        let query = self
            .token
            .as_ref()
            .map(|t| t.query.to_ascii_lowercase())
            .unwrap_or_default();
        let entries = self.cached_entries.as_deref().unwrap_or(&[]);

        let mut ranked: Vec<(u8, &String)> = Vec::new();
        for path in entries {
            if let Some(rank) = path_match_rank(path, &query) {
                ranked.push((rank, path));
            }
        }
        ranked.sort_by(|(r1, p1), (r2, p2)| r1.cmp(r2).then_with(|| p1.cmp(p2)));
        self.matches = ranked.into_iter().map(|(_, p)| p.clone()).collect();
        self.selected = 0;
    }
}

/// Finds an active `@query` token ending at `col` on `line`, where `@` is at
/// index 0 or immediately preceded by whitespace.
pub fn find_at_token(line: &str, col: usize) -> Option<AtToken> {
    let col = col.min(line.len());
    if !line.is_char_boundary(col) {
        return None;
    }
    let prefix = &line[..col];
    let start_byte = prefix
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);

    let token = &prefix[start_byte..];
    let query = token.strip_prefix('@')?;
    Some(AtToken {
        start_byte,
        end_byte: col,
        query: query.to_string(),
    })
}

/// Breadth-first scan of relative files and directories under `cwd`, skipping
/// `.git/` and stopping once `max_entries` items have been collected.
pub fn scan_workspace_paths(cwd: &Path, max_entries: usize) -> Vec<String> {
    let mut results = Vec::new();
    if max_entries == 0 {
        return results;
    }

    let mut queue: VecDeque<PathBuf> = VecDeque::new();
    queue.push_back(PathBuf::new());

    while let Some(rel_dir) = queue.pop_front() {
        let abs_dir = if rel_dir.as_os_str().is_empty() {
            cwd.to_path_buf()
        } else {
            cwd.join(&rel_dir)
        };
        let Ok(read_dir) = fs::read_dir(&abs_dir) else {
            continue;
        };

        let mut children: Vec<(String, PathBuf, bool)> = Vec::new();
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            let is_dir = ft.is_dir();
            let child_rel = if rel_dir.as_os_str().is_empty() {
                PathBuf::from(&name)
            } else {
                rel_dir.join(&name)
            };
            children.push((name, child_rel, is_dir));
        }
        children.sort_by(|a, b| a.0.cmp(&b.0));

        for (_, child_rel, is_dir) in children {
            let mut display = child_rel.to_string_lossy().replace('\\', "/");
            if is_dir {
                display.push('/');
                queue.push_back(child_rel);
            }
            results.push(display);
            if results.len() >= max_entries {
                return results;
            }
        }
    }
    results
}

fn path_match_rank(path: &str, query_lower: &str) -> Option<u8> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let lower = path.to_ascii_lowercase();
    if lower.starts_with(query_lower) {
        return Some(0);
    }
    let trimmed = lower.trim_end_matches('/');
    if let Some(base) = trimmed.rsplit('/').next() {
        if base.starts_with(query_lower) {
            return Some(1);
        }
    }
    if lower.contains(query_lower) {
        return Some(2);
    }
    None
}

/// Renders the `@` file completion popup into `area` above the top rule.
pub fn render_file_complete(frame: &mut Frame<'_>, area: Rect, complete: &FileComplete) {
    if !complete.is_open() || area.height == 0 || area.width == 0 {
        return;
    }

    let query = complete
        .token
        .as_ref()
        .map(|t| t.query.as_str())
        .unwrap_or("");
    let total = complete.matches.len();
    let header_line = if total == 0 {
        let mut l = vec![Span::styled(
            format!("Files matching '@{query}' · "),
            Style::default().fg(Color::DarkGray).add_modifier(Modifier::BOLD),
        )];
        l.extend(super::format_ui::styled_key_hints("Esc Close", " · ").spans);
        Line::from(l)
    } else {
        let mut l = vec![Span::styled(
            format!("Files ({}/{}) · ", complete.selected + 1, total),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )];
        l.extend(super::format_ui::styled_key_hints("Tab/Enter Insert · Esc Close", " · ").spans);
        Line::from(l)
    };

    let mut lines = vec![header_line];

    let item_budget = (area.height as usize)
        .saturating_sub(1)
        .min(MAX_VISIBLE_ITEMS);
    if item_budget == 0 {
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    if total == 0 {
        lines.push(Line::from(Span::styled(
            format!("  No files matching '@{query}'"),
            Style::default().fg(Color::DarkGray),
        )));
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    let window_len = total.min(item_budget);
    let half = window_len / 2;
    let start = if complete.selected <= half {
        0
    } else if complete.selected + (window_len - half) >= total {
        total.saturating_sub(window_len)
    } else {
        complete.selected - half
    };
    let end = (start + window_len).min(total);

    for idx in start..end {
        let selected = idx == complete.selected;
        let marker = if selected { "▸ " } else { "  " };
        let path = &complete.matches[idx];
        let is_dir = path.ends_with('/');
        let base_color = if is_dir { Color::Blue } else { Color::Reset };
        let style = if selected {
            Style::default()
                .fg(if is_dir { Color::Cyan } else { Color::Reset })
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(base_color)
        };
        lines.push(Line::from(vec![
            Span::styled(marker, style),
            Span::styled(path.clone(), style),
        ]));
    }

    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "backmux-complete-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn find_at_token_requires_start_or_whitespace_before_at() {
        assert_eq!(
            find_at_token("@foo", 4),
            Some(AtToken {
                start_byte: 0,
                end_byte: 4,
                query: "foo".into()
            })
        );
        assert_eq!(
            find_at_token("open @src/m", 11),
            Some(AtToken {
                start_byte: 5,
                end_byte: 11,
                query: "src/m".into()
            })
        );
        // Email address should not trigger `@` file completion.
        assert_eq!(find_at_token("user@host", 9), None);
        // Trailing space ends the `@` token.
        assert_eq!(find_at_token("@foo ", 5), None);
    }

    #[test]
    fn scans_temp_dir_skipping_git_and_filters_matches() {
        let root = make_temp_dir("scan");
        fs::create_dir_all(root.join(".git/objects")).unwrap();
        fs::write(root.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("README.md"), "hello\n").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();

        let mut comp = FileComplete::new();
        comp.sync_from_input(0, "@", 1, &root);
        assert!(comp.is_open());
        assert!(!comp.matches().iter().any(|p| p.contains(".git")));
        assert!(comp.matches().contains(&"README.md".to_string()));
        assert!(comp.matches().contains(&"src/".to_string()));
        assert!(comp.matches().contains(&"src/main.rs".to_string()));

        comp.sync_from_input(0, "check @main", 11, &root);
        assert_eq!(comp.selected_path(), Some("src/main.rs"));
        assert_eq!(
            comp.accept_selection(),
            Some((6, 11, "src/main.rs".to_string()))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_respects_max_entry_bound() {
        let root = make_temp_dir("bound");
        for i in 0..10 {
            fs::write(root.join(format!("file-{i}.txt")), "x").unwrap();
        }
        let paths = scan_workspace_paths(&root, 4);
        assert_eq!(paths.len(), 4);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dismiss_hides_popup_until_token_changes() {
        let root = make_temp_dir("dismiss");
        fs::write(root.join("alpha.txt"), "a").unwrap();

        let mut comp = FileComplete::new();
        comp.sync_from_input(0, "@al", 3, &root);
        assert!(comp.is_open());

        comp.dismiss(0);
        assert!(!comp.is_open());

        // Continuing the same `@` token stays dismissed.
        comp.sync_from_input(0, "@alp", 4, &root);
        assert!(!comp.is_open());

        // Starting a new `@` token after whitespace reopens it.
        comp.sync_from_input(0, "@alp @al", 8, &root);
        assert!(comp.is_open());

        let _ = fs::remove_dir_all(&root);
    }
}
