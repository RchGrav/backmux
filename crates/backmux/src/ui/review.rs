//! Cache one rendered file while navigating a review. Each new ACP edit
//! invalidates that file's rows, even if its path and line count stay the same.

use std::cell::{Ref, RefCell};

use ratatui::text::Line;

use super::diff_files::{ChangedFile, Source};
use super::diff_view::{
    diff_visual_layout, diff_visual_lines, slice_from_col, wrap_text_chunks, DiffLayout,
};
use super::format_ui::sanitize_agent_text;
use super::input_wrap::display_width;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum View {
    #[default]
    Diff,
    Before,
    After,
}

impl View {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Diff => "Diff",
            Self::Before => "Before",
            Self::After => "After",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Key {
    revision: u64,
    view: View,
    width: u16,
    wrap: bool,
    offset: usize,
}

#[derive(Debug)]
pub(super) struct Review {
    key: Key,
    pub(super) layout: DiffLayout,
    pub(super) rows: Vec<Line<'static>>,
}

#[derive(Default, Debug)]
pub(super) struct Cache(RefCell<Option<Review>>);

impl Cache {
    pub(super) fn get(
        &self,
        file: &ChangedFile,
        view: View,
        width: u16,
        wrap: bool,
        offset: usize,
    ) -> Ref<'_, Review> {
        let key = Key {
            revision: file.revision,
            view,
            width,
            wrap,
            offset,
        };
        if self.0.borrow().as_ref().map(|r| &r.key) != Some(&key) {
            let mut rows = Vec::new();
            let mut max_h_scroll = 0;
            let mut add_text = |text: &str| {
                for line in text.lines() {
                    let clean = sanitize_agent_text(line);
                    if wrap && width > 0 {
                        rows.extend(
                            wrap_text_chunks(&clean, width as usize)
                                .into_iter()
                                .map(|s| Line::from(s.to_owned())),
                        );
                    } else {
                        max_h_scroll =
                            max_h_scroll.max(display_width(&clean).saturating_sub(width as usize));
                        rows.push(Line::from(slice_from_col(&clean, offset).to_owned()));
                    }
                }
                if text.is_empty() {
                    rows.push(Line::from("Empty file"));
                }
            };
            if !file.has_text() {
                add_text(&file.description());
            } else if file.source == Source::ToolInput {
                add_text("Text from tool input");
            }
            let mut hunk_rows = vec![];
            if view == View::Diff && file.source != Source::Metadata {
                let layout = diff_visual_layout(&file.diff, width, wrap);
                max_h_scroll = max_h_scroll.max(layout.max_h_scroll);
                hunk_rows = layout
                    .hunk_rows
                    .into_iter()
                    .map(|row| row + rows.len())
                    .collect();
                rows.extend(diff_visual_lines(&file.diff, width, wrap, offset));
            } else if view != View::Diff {
                let text = match view {
                    View::Before => file.old.as_deref().unwrap_or("No previous text reported."),
                    _ if !file.has_text() => "No resulting file text reported.",
                    _ => &file.new,
                };
                add_text(text);
            }
            let layout = DiffLayout {
                total_rows: rows.len(),
                max_h_scroll,
                hunk_rows,
            };
            self.0.replace(Some(Review { key, layout, rows }));
        }
        Ref::map(self.0.borrow(), |r| r.as_ref().unwrap())
    }
}
