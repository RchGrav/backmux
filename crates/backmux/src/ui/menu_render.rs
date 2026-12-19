//! Rendering for the inline `/` and `.` command menus above the input rules.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::input_wrap::{char_display_width, display_width};
use super::menu::{CommandMenu, MenuPrefix};
use super::registry::CommandGroup;

const MAX_VISIBLE_ITEMS: usize = 8;

/// Row layout item built from `CommandMenu` state and drawn by `render_command_menu`.
pub(super) enum MenuRow {
    Header(String),
    Item { index: usize, selected: bool },
    Empty(String),
}

/// Computes the visible window of headers and items for `menu` within `max_rows`.
pub(super) fn build_visible_rows(menu: &CommandMenu, max_rows: usize) -> Vec<MenuRow> {
    if max_rows == 0 {
        return Vec::new();
    }
    let items = menu.items();
    if items.is_empty() {
        return vec![MenuRow::Empty(format!(
            "No commands matching '{}{}'",
            menu.prefix().ch(),
            menu.query()
        ))];
    }

    let item_budget = max_rows.saturating_sub(1).clamp(1, MAX_VISIBLE_ITEMS);
    let total = items.len();
    let window_len = total.min(item_budget);
    let selected = menu.selected_index();
    let half = window_len / 2;
    let start = if selected <= half {
        0
    } else if selected + (window_len - half) >= total {
        total.saturating_sub(window_len)
    } else {
        selected - half
    };
    let end = (start + window_len).min(total);

    let mut rows = Vec::with_capacity(window_len + 3);
    let show_group_headers = menu.query().is_empty();
    let mut last_group: Option<&CommandGroup> = None;
    for (idx, item) in items.iter().enumerate().take(end).skip(start) {
        let need_header = if show_group_headers {
            last_group != Some(&item.group) && rows.len() + 1 < max_rows
        } else {
            rows.is_empty() && rows.len() + 1 < max_rows
        };
        if need_header {
            let first_header = rows.is_empty();
            let title = if menu.prefix() == MenuPrefix::Dot && first_header {
                "Backmux commands".to_string()
            } else if !show_group_headers {
                if items.iter().any(|i| i.is_harness) {
                    "Commands".to_string()
                } else {
                    "Backmux commands".to_string()
                }
            } else {
                match &item.group {
                    CommandGroup::Harness(h) => format!("{} commands", crate::acp::harnesses::harness_label(h)),
                    CommandGroup::Interface => "Interface commands".to_string(),
                    CommandGroup::Backmux => "Backmux commands".to_string(),
                }
            };
            let label = if first_header {
                format!(
                    "{title} ({}/{total}) · Tab complete · Enter run · Esc close",
                    selected + 1
                )
            } else {
                title
            };
            rows.push(MenuRow::Header(label));
            last_group = Some(&item.group);
        }
        if rows.len() < max_rows {
            rows.push(MenuRow::Item {
                index: idx,
                selected: idx == selected,
            });
        }
    }
    rows
}

/// Renders the `/` or `.` command menu into `area` above the top horizontal rule.
pub fn render_command_menu(frame: &mut Frame<'_>, area: Rect, menu: &CommandMenu) {
    if !menu.is_open() || area.height == 0 || area.width == 0 {
        return;
    }

    let rows = build_visible_rows(menu, area.height as usize);
    let items = menu.items();
    let mut lines = Vec::with_capacity(rows.len());
    for row in rows {
        match row {
            MenuRow::Header(text) => {
                lines.push(Line::from(Span::styled(
                    text,
                    Style::default()
                        .fg(Color::DarkGray)
                        .add_modifier(Modifier::BOLD),
                )));
            }
            MenuRow::Empty(text) => {
                lines.push(Line::from(Span::styled(
                    text,
                    Style::default().fg(Color::DarkGray),
                )));
            }
            MenuRow::Item { index, selected } => {
                let item = &items[index];
                let marker = if selected { "▸ " } else { "  " };
                let name_style = if selected {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                } else {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD)
                };
                let desc_style = if selected {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };
                let dim = Style::default().fg(Color::DarkGray);
                let name_w = display_width(&item.slash_name);
                let name_pad = 12usize.saturating_sub(name_w);
                let name_col = format!("{}{}", item.slash_name, " ".repeat(name_pad));
                let left_w = 2 + name_w + name_pad + 1;
                let source_tag = if item.source_label.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", item.source_label)
                };
                let source_w = display_width(&source_tag);
                let total_w = usize::from(area.width);
                let mid_budget = total_w.saturating_sub(left_w + source_w);

                let full_mid = if item.usage.is_empty() {
                    item.description.clone()
                } else {
                    format!("{}  {}", item.description, item.usage)
                };
                let shown_mid = truncate_width(&full_mid, mid_budget);
                let desc_len = item.description.chars().count();
                let mut spans = vec![
                    Span::styled(marker, desc_style),
                    Span::styled(name_col, name_style),
                    Span::raw(" "),
                ];
                if shown_mid.chars().count() <= desc_len {
                    spans.push(Span::styled(shown_mid.clone(), desc_style));
                } else {
                    spans.push(Span::styled(item.description.clone(), desc_style));
                    let rest: String = shown_mid.chars().skip(desc_len).collect();
                    spans.push(Span::styled(rest, dim));
                }
                if !source_tag.is_empty() {
                    let pad = mid_budget.saturating_sub(display_width(&shown_mid));
                    if pad > 0 {
                        spans.push(Span::raw(" ".repeat(pad)));
                    }
                    spans.push(Span::styled(source_tag, dim));
                }
                lines.push(Line::from(spans));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), area);
}

pub(super) fn truncate_width(s: &str, max_w: usize) -> String {
    if display_width(s) <= max_w {
        return s.to_string();
    }
    if max_w == 0 {
        return String::new();
    }
    if max_w == 1 {
        return "…".to_string();
    }
    let limit = max_w - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let cw = char_display_width(ch);
        if used + cw > limit {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}
