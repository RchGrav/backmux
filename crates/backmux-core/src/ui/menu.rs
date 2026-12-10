//! Interactive `/` and `.` command menus rendered above the input rules.
//!
//! Both menus filter by command-name prefix only (no substring or description
//! matching), with exact matches first. `/` shows the attached agent's
//! commands first, then interface commands, then Backmux CLI commands (plain
//! names, no `/<harness>:` prefix; when a name collides, the agent's entry
//! appears immediately before Backmux's). `.` shows Backmux commands only.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::registry::{is_interface_command, CommandGroup, HarnessCommand, BACKMUX_COMMANDS};
use super::setup::is_agent_command;

const MAX_VISIBLE_ITEMS: usize = 8;

/// Leading trigger character that opened the command menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuPrefix {
    #[default]
    Slash,
    Dot,
}

impl MenuPrefix {
    fn ch(self) -> char {
        match self {
            Self::Slash => '/',
            Self::Dot => '.',
        }
    }
}

/// One filtered command entry displayed in the `/` or `.` command menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub group: CommandGroup,
    /// Bare command name without leading `/` or `.`.
    pub name: String,
    /// Display name including leading `/` or `.` (for example `"/list"` or `".ps"`).
    pub slash_name: String,
    pub description: String,
    pub usage: String,
    /// Source label shown on the right when commands can collide (`"Backmux"` or harness name).
    pub source_label: String,
    pub requires_args: bool,
    pub is_harness: bool,
}

impl MenuItem {
    /// Text inserted into the input box when completing this command.
    pub fn completion_text(&self) -> String {
        if self.requires_args {
            format!("{} ", self.slash_name)
        } else {
            self.slash_name.clone()
        }
    }
}

/// Interactive state for the inline `/` and `.` command menus.
#[derive(Debug, Clone, Default)]
pub struct CommandMenu {
    open: bool,
    dismissed: bool,
    prefix: MenuPrefix,
    query: String,
    items: Vec<MenuItem>,
    selected: usize,
    harness_commands: Vec<HarnessCommand>,
    hide_agent_commands: bool,
}

impl CommandMenu {
    pub fn new() -> Self { Self::default() }
    pub fn harness_commands(&self) -> &[HarnessCommand] { &self.harness_commands }
    pub fn is_open(&self) -> bool { self.open }
    pub fn items(&self) -> &[MenuItem] { &self.items }
    pub fn selected_item(&self) -> Option<&MenuItem> { self.items.get(self.selected) }
    pub fn selected_index(&self) -> usize { self.selected }
    pub fn enter_takes_selection(&self) -> bool { !self.items.is_empty() }

    pub fn set_harness_commands(&mut self, commands: Vec<HarnessCommand>) {
        self.harness_commands = commands;
        if self.open { self.rebuild_items(); }
    }

    pub fn set_hide_agent_commands(&mut self, hide: bool) {
        self.hide_agent_commands = hide;
        if self.open { self.rebuild_items(); }
    }

    /// Closes the menu and suppresses auto-reopen until the input leaves `/` or `.` mode.
    pub fn dismiss(&mut self) {
        self.open = false;
        self.dismissed = true;
    }

    /// Closes the menu without suppressing future opens.
    pub fn close(&mut self) {
        self.open = false;
        self.dismissed = false;
        self.query.clear();
        self.items.clear();
        self.selected = 0;
    }

    pub fn select_prev(&mut self) {
        if !self.items.is_empty() {
            self.selected = if self.selected == 0 { self.items.len() - 1 } else { self.selected - 1 };
        }
    }

    pub fn select_next(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
        }
    }

    /// Synchronizes the menu state with the current input buffer.
    ///
    /// Opens when the input is a single line starting with `/` or `.` and
    /// containing no whitespace yet. Closes once the user adds arguments or
    /// clears the trigger character.
    pub fn sync_from_input(&mut self, lines: &[String]) {
        let active = if lines.len() == 1 {
            if let Some(rest) = lines[0].strip_prefix('/') {
                (!rest.chars().any(char::is_whitespace)).then_some((MenuPrefix::Slash, rest))
            } else if let Some(rest) = lines[0].strip_prefix('.') {
                let valid_dot = !rest.chars().any(char::is_whitespace)
                    && !rest.starts_with('/')
                    && !rest.starts_with('.');
                valid_dot.then_some((MenuPrefix::Dot, rest))
            } else {
                None
            }
        } else {
            None
        };

        let Some((prefix, query)) = active else {
            self.open = false;
            self.dismissed = false;
            self.query.clear();
            self.items.clear();
            self.selected = 0;
            return;
        };

        if self.dismissed {
            return;
        }

        let changed = !self.open || self.prefix != prefix || self.query != query;
        self.open = true;
        if changed {
            self.prefix = prefix;
            self.query = query.to_string();
            self.rebuild_items();
        }
    }

    pub fn desired_height(&self, max_rows: u16) -> u16 {
        if !self.open || max_rows == 0 {
            return 0;
        }
        let rows = self.build_visible_rows(max_rows as usize).len();
        (rows as u16).min(max_rows)
    }

    fn rebuild_items(&mut self) {
        let q = self.query.to_ascii_lowercase();
        let pfx = self.prefix.ch();
        let include_harness = self.prefix == MenuPrefix::Slash && !self.harness_commands.is_empty();

        // Key: (not_exact: u8, group_order: u8, original_idx: usize)
        let mut matches: Vec<(u8, u8, usize, MenuItem)> = Vec::new();

        if include_harness {
            for (idx, cmd) in self.harness_commands.iter().enumerate() {
                if let Some(exact_rank) = prefix_rank(&cmd.name, &q) {
                    matches.push((
                        exact_rank,
                        0,
                        idx,
                        MenuItem {
                            group: CommandGroup::Harness(cmd.harness.clone()),
                            name: cmd.name.clone(),
                            slash_name: format!("{pfx}{}", cmd.name),
                            description: cmd.description.clone(),
                            usage: cmd.usage.clone(),
                            source_label: cmd.harness.clone(),
                            requires_args: false,
                            is_harness: true,
                        },
                    ));
                }
            }
        }

        for (idx, cmd) in BACKMUX_COMMANDS.iter().enumerate() {
            if self.hide_agent_commands && is_agent_command(cmd.name) {
                continue;
            }
            if let Some(exact_rank) = prefix_rank(cmd.name, &q) {
                let is_iface = is_interface_command(cmd.name);
                let group = if is_iface {
                    CommandGroup::Interface
                } else {
                    CommandGroup::Backmux
                };
                let group_order = if is_iface { 1 } else { 2 };
                let source_label = if include_harness {
                    "Backmux".to_string()
                } else {
                    String::new()
                };
                matches.push((
                    exact_rank,
                    group_order,
                    idx,
                    MenuItem {
                        group,
                        name: cmd.name.to_string(),
                        slash_name: format!("{pfx}{}", cmd.name),
                        description: cmd.description.to_string(),
                        usage: cmd.usage.to_string(),
                        source_label,
                        requires_args: cmd.requires_args,
                        is_harness: false,
                    },
                ));
            }
        }

        matches.sort_by_key(|(exact_rank, group_order, idx, _)| (*exact_rank, *group_order, *idx));
        self.items = matches.into_iter().map(|(_, _, _, item)| item).collect();
        self.selected = 0;
    }

    fn build_visible_rows(&self, max_rows: usize) -> Vec<MenuRow> {
        if max_rows == 0 {
            return Vec::new();
        }
        if self.items.is_empty() {
            return vec![MenuRow::Empty(format!(
                "No commands matching '{}{}'",
                self.prefix.ch(),
                self.query
            ))];
        }

        let item_budget = max_rows.saturating_sub(1).clamp(1, MAX_VISIBLE_ITEMS);
        let total = self.items.len();
        let window_len = total.min(item_budget);
        let half = window_len / 2;
        let start = if self.selected <= half {
            0
        } else if self.selected + (window_len - half) >= total {
            total.saturating_sub(window_len)
        } else {
            self.selected - half
        };
        let end = (start + window_len).min(total);

        let mut rows = Vec::with_capacity(window_len + 3);
        let mut last_group: Option<&CommandGroup> = None;
        for idx in start..end {
            let item = &self.items[idx];
            if last_group != Some(&item.group) && rows.len() + 1 < max_rows {
                let first_header = rows.is_empty();
                let title = if self.prefix == MenuPrefix::Dot && first_header {
                    "Backmux commands".to_string()
                } else {
                    match &item.group {
                        CommandGroup::Harness(h) => format!("{h} commands"),
                        CommandGroup::Interface => "Interface commands".to_string(),
                        CommandGroup::Backmux => "Backmux commands".to_string(),
                    }
                };
                let label = if first_header {
                    format!("{title} ({}/{total}) · Tab complete · Enter run · Esc close", self.selected + 1)
                } else {
                    title
                };
                rows.push(MenuRow::Header(label));
                last_group = Some(&item.group);
            }
            if rows.len() < max_rows {
                rows.push(MenuRow::Item {
                    index: idx,
                    selected: idx == self.selected,
                });
            }
        }
        rows
    }
}

enum MenuRow {
    Header(String),
    Item { index: usize, selected: bool },
    Empty(String),
}

/// Prefix-only matcher: `Some(0)` for exact match (or empty query), `Some(1)`
/// for prefix match, `None` otherwise. Never matches substrings or descriptions.
fn prefix_rank(name: &str, query_lower: &str) -> Option<u8> {
    if query_lower.is_empty() {
        return Some(1);
    }
    let name_lower = name.to_ascii_lowercase();
    if name_lower == query_lower {
        Some(0)
    } else if name_lower.starts_with(query_lower) {
        Some(1)
    } else {
        None
    }
}

/// Renders the `/` or `.` command menu into `area` above the top horizontal rule.
pub fn render_command_menu(frame: &mut Frame<'_>, area: Rect, menu: &CommandMenu) {
    if !menu.is_open() || area.height == 0 || area.width == 0 {
        return;
    }

    let rows = menu.build_visible_rows(area.height as usize);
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
                let item = &menu.items[index];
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
                let name_col = format!("{:<12}", item.slash_name);
                let left_w = 2 + name_col.chars().count() + 1;
                let source_tag = if item.source_label.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", item.source_label)
                };
                let source_w = source_tag.chars().count();
                let total_w = usize::from(area.width);
                let mid_budget = total_w.saturating_sub(left_w + source_w);

                let full_mid = if item.usage.is_empty() {
                    item.description.clone()
                } else {
                    format!("{}  {}", item.description, item.usage)
                };
                let shown_mid = truncate_chars(&full_mid, mid_budget);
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
                    let pad = mid_budget.saturating_sub(shown_mid.chars().count());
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

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    if max_chars == 0 {
        return String::new();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let head: String = s.chars().take(max_chars - 1).collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_only_never_matches_substrings_or_descriptions() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&["/mo".to_string()]);
        let names: Vec<_> = menu.items().iter().map(|i| i.slash_name.as_str()).collect();
        assert!(names.contains(&"/monitor"));
        assert!(!names.contains(&"/purge"), "description 'Remove' must not match /mo: {names:?}");
        assert!(!names.contains(&"/remote"), "substring 'mo' must not match /mo: {names:?}");
    }

    #[test]
    fn collisions_place_agent_first_and_backmux_second_with_source_labels() {
        let mut menu = CommandMenu::new();
        menu.set_harness_commands(vec![
            HarnessCommand {
                harness: "claude".into(),
                name: "help".into(),
                description: "Agent help".into(),
                usage: String::new(),
            },
            HarnessCommand {
                harness: "claude".into(),
                name: "review".into(),
                description: "Review diff".into(),
                usage: "[path]".into(),
            },
        ]);
        menu.sync_from_input(&["/help".to_string()]);
        assert_eq!(menu.items().len(), 2);
        assert_eq!(menu.items()[0].slash_name, "/help");
        assert!(menu.items()[0].is_harness);
        assert_eq!(menu.items()[0].source_label, "claude");
        assert_eq!(menu.items()[1].slash_name, "/help");
        assert!(!menu.items()[1].is_harness);
        assert_eq!(menu.items()[1].source_label, "Backmux");
    }

    #[test]
    fn dot_menu_shows_backmux_commands_only_and_ignores_paths() {
        let mut menu = CommandMenu::new();
        menu.set_harness_commands(vec![HarnessCommand {
            harness: "claude".into(),
            name: "review".into(),
            description: "Review".into(),
            usage: String::new(),
        }]);
        menu.sync_from_input(&[".".to_string()]);
        assert!(menu.is_open());
        assert!(menu.items().iter().all(|i| !i.is_harness && i.slash_name.starts_with('.')));
        menu.sync_from_input(&["./configure".to_string()]);
        assert!(!menu.is_open());
        menu.sync_from_input(&["...".to_string()]);
        assert!(!menu.is_open());
    }

    #[test]
    fn esc_dismisses_until_leaving_trigger_mode() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&["/li".to_string()]);
        assert!(menu.is_open());
        menu.dismiss();
        assert!(!menu.is_open());
        menu.sync_from_input(&["/lis".to_string()]);
        assert!(!menu.is_open());
        menu.sync_from_input(&[String::new()]);
        menu.sync_from_input(&["/".to_string()]);
        assert!(menu.is_open());
    }
}
