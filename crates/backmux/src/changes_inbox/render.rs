//! Renders the floating ACP changes window body into styled row spans for the
//! Backmux compositor (`src/console/mux_changes.c`).

use crate::util::text::{char_display_width, display_width, wrap_text_chunks};

use super::ui::{
    CellRole, ChangesInbox, FileMode, InboxSpan, InboxView, RenderedInbox,
};

fn sp(role: CellRole, text: impl Into<String>) -> InboxSpan {
    InboxSpan {
        role,
        text: text.into(),
    }
}

// Keep the filename visible when the directory does not fit.
fn path_column(path: &str, width: usize) -> String {
    let mut text = path.to_owned();
    if display_width(path) > width {
        let mut remaining = width.saturating_sub(1);
        let mut start = path.len();
        for (i, ch) in path.char_indices().rev() {
            let Some(rest) = remaining.checked_sub(char_display_width(ch)) else { break };
            remaining = rest;
            start = i;
        }
        text = format!("…{}", &path[start..]);
    }
    text.push_str(&" ".repeat(width.saturating_sub(display_width(&text)) + 2));
    text
}

// Keep the list and mouse targets stationary as the selected path changes.
fn path_rows(path: &str, cols: usize, page: usize) -> [Vec<InboxSpan>; 2] {
    let width = cols.saturating_sub(2).max(1);
    let mut chunks = wrap_text_chunks(path, width);
    let mut prefix = " ".to_owned();
    let mut start = 0;
    if chunks.len() > 2 {
        chunks = wrap_text_chunks(path, width.saturating_sub(13).max(1));
        let pages = chunks.len().div_ceil(2);
        let index = page % pages;
        prefix = format!(" v {}/{} ", index + 1, pages);
        start = index * 2;
    }
    let indent = " ".repeat(prefix.len());
    [prefix, indent].map(|label| {
        let text = chunks.get(start).map_or("", String::as_str);
        start += 1;
        vec![sp(CellRole::FooterKey, label), sp(CellRole::Normal, text)]
    })
}

impl ChangesInbox {
    pub fn render(&mut self, body_rows: usize, body_cols: usize) -> RenderedInbox {
        let rows_cap = body_rows.max(3);
        let cols_cap = body_cols.max(1);
        let filter_shown =
            self.filter_editing || !self.filter_query.is_empty() || !self.exclusions.is_empty();
        let vp = Self::viewport_rows(rows_cap, &self.view, filter_shown);
        self.clamp_selection(vp);

        match self.view.clone() {
            InboxView::Agents => self.render_agents(rows_cap, cols_cap, vp),
            InboxView::Files { broker_id } => {
                self.render_files(&broker_id, rows_cap, cols_cap, vp)
            }
            InboxView::File {
                broker_id,
                path,
                mode,
            } => self.render_file(&broker_id, &path, mode, rows_cap, cols_cap, vp, filter_shown),
        }
    }

    fn render_agents(&self, rows_cap: usize, cols_cap: usize, vp: usize) -> RenderedInbox {
        let name_width = cols_cap.saturating_sub(56).clamp(15, 24);
        let total_files: usize = self.agents.iter().map(|a| a.files.len()).sum();
        let title = format!(
            "Changes · {} agent{} · {} file{}",
            self.agents.len(),
            if self.agents.len() == 1 { "" } else { "s" },
            total_files,
            if total_files == 1 { "" } else { "s" }
        );
        let mut rows: Vec<Vec<InboxSpan>> = Vec::with_capacity(rows_cap);
        rows.push(vec![sp(
            CellRole::Dim,
            format!("   {:<name_width$}  Harness             Files   Changes       State", "Agent"),
        )]);

        if self.agents.is_empty() {
            rows.push(vec![sp(
                CellRole::Dim,
                "  No agent file changes recorded in this store yet.",
            )]);
        } else {
            for idx in self.scroll..(self.scroll + vp).min(self.agents.len()) {
                let ag = &self.agents[idx];
                let sel = idx == self.selected;
                let unread = self.seen_rev.get(&ag.broker_id).copied() != Some(ag.revision);
                let base = if sel { CellRole::Selected } else { CellRole::Normal };
                let mark = if sel { "▸" } else if unread { "●" } else { " " };
                let mark_role = if sel {
                    CellRole::Selected
                } else if unread {
                    CellRole::Unread
                } else {
                    CellRole::Normal
                };
                let state = if ag.running { "running" } else { "ended" };
                rows.push(vec![
                    sp(mark_role, format!(" {mark} ")),
                    sp(base, format!("{:<name_width$.name_width$}  ", ag.title)),
                    sp(if sel { CellRole::Selected } else { CellRole::Accent },
                       format!("{:<18.18}  ", crate::agent_registry::harness_label(&ag.harness))),
                    sp(base, format!("{:>4}    ", ag.files.len())),
                    sp(if sel { CellRole::SelStatAdd } else { CellRole::StatAdd }, format!("+{:<5}", ag.added)),
                    sp(if sel { CellRole::SelStatDel } else { CellRole::StatDel }, format!("-{:<6} ", ag.removed)),
                    sp(if sel { CellRole::Selected } else { CellRole::Dim }, state),
                ]);
            }
        }
        while rows.len() + 1 < rows_cap {
            rows.push(Vec::new());
        }
        rows.push(footer(&[
            ("Enter", "Open agent"),
            ("↑↓", "Select"),
            ("Esc", "Close"),
        ]));
        RenderedInbox { title, rows }
    }

    fn render_files(
        &self,
        broker_id: &str,
        rows_cap: usize,
        cols_cap: usize,
        vp: usize,
    ) -> RenderedInbox {
        let Some(ag) = self.agents.iter().find(|a| a.broker_id == broker_id) else {
            return self.render_agents(rows_cap, cols_cap, vp);
        };
        let title = format!(
            "Changes · {} via {} · {} file{}",
            ag.title,
            crate::agent_registry::harness_label(&ag.harness),
            ag.files.len(),
            if ag.files.len() == 1 { "" } else { "s" }
        );
        let mut rows: Vec<Vec<InboxSpan>> = Vec::with_capacity(rows_cap);
        rows.push(vec![
            sp(CellRole::FooterKey, " ‹ Inbox "),
            sp(CellRole::Dim, format!(" │ {} ", ag.cwd.display())),
        ]);
        let path_width = cols_cap.saturating_sub(37).max(10);
        rows.push(vec![sp(
            CellRole::Dim,
            format!("   {:<path_width$}  Added   Removed   Status", "File"),
        )]);

        for (idx, f) in ag
            .files
            .iter()
            .enumerate()
            .take((self.scroll + vp).min(ag.files.len()))
            .skip(self.scroll)
        {
            let sel = idx == self.selected;
            let base = if sel { CellRole::Selected } else { CellRole::Normal };
            let status = if !f.has_counts() && f.previous_path.is_none() {
                "reported"
            } else if f.report.is_some() {
                f.operation
            } else if f.excerpt {
                "excerpt"
            } else if !f.on_disk {
                "missing"
            } else if f.diff.added == 0 && f.diff.removed == 0 {
                "reverted"
            } else if f.old.is_none() {
                "new file"
            } else if f.updated {
                "edited on disk"
            } else {
                "modified"
            };
            rows.push(vec![
                sp(base, if sel { " ▸ " } else { "   " }),
                sp(base, path_column(&f.display_path, path_width)),
                sp(
                    if sel { CellRole::SelStatAdd } else { CellRole::StatAdd },
                    if f.has_counts() { format!("+{:<6} ", f.diff.added) } else { "—       ".to_owned() },
                ),
                sp(
                    if sel { CellRole::SelStatDel } else { CellRole::StatDel },
                    if f.has_counts() { format!("-{:<8} ", f.diff.removed) } else { "—         ".to_owned() },
                ),
                sp(if sel { CellRole::Selected } else { CellRole::Dim }, status),
            ]);
        }
        while rows.len() + 3 < rows_cap {
            rows.push(Vec::new());
        }
        if let Some(file) = ag.files.get(self.selected) {
            rows.extend(path_rows(&file.review_path(), cols_cap, self.path_page));
        }
        rows.push(footer(&[
            ("Enter", "Review file"),
            ("e", "Edit in pane"),
            ("Bksp", "All agents"),
            ("Esc", "Close"),
        ]));
        RenderedInbox { title, rows }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_file(
        &self,
        broker_id: &str,
        path: &str,
        mode: FileMode,
        rows_cap: usize,
        cols_cap: usize,
        vp: usize,
        filter_shown: bool,
    ) -> RenderedInbox {
        let Some(ag) = self.agents.iter().find(|a| a.broker_id == broker_id) else {
            return self.render_agents(rows_cap, cols_cap, vp);
        };
        let Some(file) = ag.files.iter().find(|f| f.display_path == path) else {
            return self.render_files(broker_id, rows_cap, cols_cap, vp);
        };
        let title = if file.has_counts() {
            format!("{} · {} (+{} -{})", ag.title, file.display_path, file.diff.added, file.diff.removed)
        } else {
            format!("{} · {} · {}", ag.title, file.display_path, file.operation)
        };
        let mut rows: Vec<Vec<InboxSpan>> = Vec::with_capacity(rows_cap);

        let tab = |active: bool, label: &str| {
            sp(
                if active {
                    CellRole::TabActive
                } else {
                    CellRole::TabIdle
                },
                label,
            )
        };
        rows.push(vec![
            sp(CellRole::FooterKey, " ‹ Files "),
            sp(CellRole::Dim, "│ "),
            tab(mode == FileMode::Diff, " d Diff "),
            sp(CellRole::Normal, " "),
            tab(mode == FileMode::Before, " b Before "),
            sp(CellRole::Normal, " "),
            tab(mode == FileMode::After, " a After "),
            sp(CellRole::Normal, " "),
            tab(filter_shown, " / Filter "),
            sp(CellRole::Normal, " "),
            sp(CellRole::TabIdle, " e Edit "),
        ]);

        if filter_shown {
            let cursor = if self.filter_editing { "▌" } else { "" };
            let sim_note = if self.exclusions.is_empty() {
                String::new()
            } else {
                format!(" · {} similar pattern(s) hidden (c Clear)", self.exclusions.len())
            };
            rows.push(vec![
                sp(CellRole::Accent, " Filter: "),
                sp(CellRole::Normal, format!("{}{}", self.filter_query, cursor)),
                sp(CellRole::Dim, sim_note),
            ]);
        }

        let vis = self
            .cached_visible_file_rows()
            .map(std::borrow::Cow::Borrowed)
            .unwrap_or_else(|| {
                std::borrow::Cow::Owned(self.compute_visible_file_rows(file, mode))
            });
        rows.extend(path_rows(&file.review_path(), cols_cap, self.path_page));
        rows.push(vec![sp(
            CellRole::Dim,
            format!(
                " {} line(s) shown{}",
                vis.len(),
                if file.excerpt {
                    " · Latest edit excerpt"
                } else if file.updated {
                    " · live disk updated"
                } else {
                    ""
                }
            ),
        )]);

        if vis.is_empty() {
            rows.push(vec![sp(
                CellRole::Dim,
                if file.report.is_some() && mode != FileMode::Diff {
                    "  The agent did not supply full file text."
                } else if !file.has_counts() {
                    "  The agent reported the operation without a usable text patch."
                } else if mode == FileMode::Before && file.old.is_none() {
                    "  New file (Before was empty)."
                } else if !self.filter_query.is_empty() || !self.exclusions.is_empty() {
                    "  No lines match the active filter. Press c to clear."
                } else {
                    "  No differences vs Before baseline (live file matches Before)."
                },
            )]);
        } else {
            for (idx, r) in vis
                .iter()
                .enumerate()
                .take((self.scroll + vp).min(vis.len()))
                .skip(self.scroll)
            {
                let sel = idx == self.selected;
                let role = if sel {
                    match r.role {
                        CellRole::Added => CellRole::SelAdded,
                        CellRole::Removed => CellRole::SelRemoved,
                        _ => CellRole::Selected,
                    }
                } else {
                    r.role
                };
                rows.push(vec![sp(role, r.display.clone())]);
            }
        }

        while rows.len() + 1 < rows_cap {
            rows.push(Vec::new());
        }
        if self.filter_editing {
            rows.push(footer(&[
                ("Enter", "Apply filter"),
                ("Esc", "Clear filter"),
            ]));
        } else {
            rows.push(footer(&[
                ("d/b/a", "Diff/Before/After"),
                ("/", "Filter"),
                ("Space", "Hide similar"),
                ("c", "Clear filter"),
                ("e", "Edit in pane"),
                ("Bksp", "Files"),
            ]));
        }
        RenderedInbox { title, rows }
    }
}

fn footer(items: &[(&str, &str)]) -> Vec<InboxSpan> {
    let mut spans = vec![sp(CellRole::Normal, " ")];
    for (idx, (k, desc)) in items.iter().enumerate() {
        if idx > 0 {
            spans.push(sp(CellRole::Dim, "  "));
        }
        spans.push(sp(CellRole::FooterKey, *k));
        spans.push(sp(CellRole::Dim, format!(" {desc}")));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_column_preserves_the_end_and_pads_using_terminal_cells() {
        for width in [16, 47, 95, 190] {
            let path = format!("{}src/試験.rs", "long-directory/".repeat(6));
            let column = path_column(&path, width);
            assert!(column.trim_end().ends_with("src/試験.rs"));
            assert_eq!(display_width(&column), width + 2);
            assert_eq!(column.starts_with('…'), display_width(&path) > width);
        }
    }

    #[test]
    fn the_path_pages_include_every_character_and_cycle_back_to_the_start() {
        let path = format!("/before/file.rs → /after/{}main.rs", "a b/界/".repeat(120));
        for cols in [48, 74, 132, 245] {
            let first = path_rows(&path, cols, 0);
            let mut result = String::new();
            for page in 0..100 {
                let rows = path_rows(&path, cols, page);
                if page > 0 && rows[0][0].text == first[0][0].text {
                    break;
                }
                for row in rows {
                    assert!(display_width(&row[0].text) + display_width(&row[1].text) <= cols);
                    result.push_str(&row[1].text);
                }
            }
            assert_eq!(result, path);
        }
    }
}
