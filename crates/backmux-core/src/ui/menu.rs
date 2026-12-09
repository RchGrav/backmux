//! Interactive `/` slash-command menu rendered above the input rules.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::registry::{CommandGroup, HarnessCommand, BACKMUX_COMMANDS};
use super::setup::is_agent_command;

const MAX_VISIBLE_ITEMS: usize = 8;

/// One filtered command entry displayed in the `/` command menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub group: CommandGroup,
    /// Display name including leading `/` (for example `"/list"` or `"/claude:review"`).
    pub slash_name: String,
    pub description: String,
    pub usage: String,
    pub requires_args: bool,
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

/// Interactive state for the inline `/` command menu.
#[derive(Debug, Clone, Default)]
pub struct CommandMenu {
    open: bool,
    dismissed: bool,
    query: String,
    items: Vec<MenuItem>,
    selected: usize,
    harness_commands: Vec<HarnessCommand>,
    hide_agent_commands: bool,
    /// Per item: true when it matched by name, not only by description.
    by_name: Vec<bool>,
    /// The query is a whole command name, hidden ones included.
    exact: bool,
}

impl CommandMenu {
    /// Creates a new closed command menu with no harness commands attached.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the dynamic harness command list shown in the second group.
    pub fn set_harness_commands(&mut self, commands: Vec<HarnessCommand>) {
        self.harness_commands = commands;
        if self.open {
            self.rebuild_items();
        }
    }

    /// Hides the agent-only commands (`agent-features off`).
    pub fn set_hide_agent_commands(&mut self, hide: bool) {
        self.hide_agent_commands = hide;
        if self.open {
            self.rebuild_items();
        }
    }

    /// Returns true while the menu popup is visible.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the currently filtered menu items (Backmux group first, harness second).
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// Returns the currently highlighted item, if any.
    pub fn selected_item(&self) -> Option<&MenuItem> {
        self.items.get(self.selected)
    }

    /// Returns the selected index in `items()`.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    /// Closes the menu and suppresses auto-reopen until the input leaves `/` mode.
    pub fn dismiss(&mut self) {
        self.open = false;
        self.dismissed = true;
    }

    /// Closes the menu without suppressing future opens (used after accepting an item).
    pub fn close(&mut self) {
        self.open = false;
        self.dismissed = false;
        self.query.clear();
        self.items.clear();
        self.by_name.clear();
        self.selected = 0;
    }

    /// Moves selection up by one item, wrapping to the bottom.
    pub fn select_prev(&mut self) {
        if self.items.is_empty() {
            return;
        }
        if self.selected == 0 {
            self.selected = self.items.len() - 1;
        } else {
            self.selected -= 1;
        }
    }

    /// Moves selection down by one item, wrapping to the top.
    pub fn select_next(&mut self) {
        if self.items.is_empty() {
            return;
        }
        self.selected = (self.selected + 1) % self.items.len();
    }

    /// Synchronizes the menu state with the current input buffer.
    ///
    /// Opens when the input is a single line starting with `/` and containing no
    /// whitespace yet. Closes once the user adds arguments or clears `/`.
    pub fn sync_from_input(&mut self, lines: &[String]) {
        let active_query = if lines.len() == 1 {
            lines[0]
                .strip_prefix('/')
                .filter(|rest| !rest.chars().any(char::is_whitespace))
        } else {
            None
        };

        let Some(query) = active_query else {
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

        let query_changed = !self.open || self.query != query;
        self.open = true;
        if query_changed {
            self.query = query.to_string();
            self.rebuild_items();
        }
    }

    /// Returns how many terminal rows the menu needs (0 when closed).
    pub fn desired_height(&self, max_rows: u16) -> u16 {
        if !self.open || max_rows == 0 {
            return 0;
        }
        let rows = self.build_visible_rows(max_rows as usize).len();
        (rows as u16).min(max_rows)
    }

    /// True when Enter should run the selected item: the typed name is
    /// incomplete and the item matched it by name. Otherwise Enter runs
    /// exactly what was typed.
    pub fn enter_takes_selection(&self) -> bool {
        !self.exact && self.by_name.get(self.selected).copied().unwrap_or(false)
    }

    fn rebuild_items(&mut self) {
        let q = self.query.to_ascii_lowercase();
        // Descriptions match only while the name is incomplete.
        self.exact = BACKMUX_COMMANDS.iter().any(|c| c.name == q)
            || self.harness_commands.iter().any(|c| format!("{}:{}", c.harness, c.name) == q);
        let max_rank = if self.exact { 1 } else { 2 };
        let mut backmux_matches: Vec<(u8, usize, MenuItem)> = Vec::new();
        for (idx, cmd) in BACKMUX_COMMANDS.iter().enumerate() {
            if self.hide_agent_commands && is_agent_command(cmd.name) {
                continue;
            }
            if let Some(rank) = match_rank(cmd.name, cmd.description, &q).filter(|r| *r <= max_rank) {
                backmux_matches.push((
                    rank,
                    idx,
                    MenuItem {
                        group: CommandGroup::Backmux,
                        slash_name: format!("/{}", cmd.name),
                        description: cmd.description.to_string(),
                        usage: cmd.usage.to_string(),
                        requires_args: cmd.requires_args,
                    },
                ));
            }
        }
        backmux_matches.sort_by_key(|(rank, idx, _)| (*rank, *idx));

        let mut harness_matches: Vec<(u8, usize, MenuItem)> = Vec::new();
        for (idx, cmd) in self.harness_commands.iter().enumerate() {
            let qualified_bare = format!("{}:{}", cmd.harness, cmd.name);
            let rank = match_rank(&qualified_bare, &cmd.description, &q)
                .or_else(|| match_rank(&cmd.name, &cmd.description, &q));
            if let Some(rank) = rank.filter(|r| *r <= max_rank) {
                harness_matches.push((
                    rank,
                    idx,
                    MenuItem {
                        group: CommandGroup::Harness(cmd.harness.clone()),
                        slash_name: cmd.qualified_slash_name(),
                        description: cmd.description.clone(),
                        usage: cmd.usage.clone(),
                        requires_args: false,
                    },
                ));
            }
        }
        harness_matches.sort_by_key(|(rank, idx, _)| (*rank, *idx));

        self.items.clear();
        self.by_name.clear();
        for (rank, _, item) in backmux_matches.into_iter().chain(harness_matches) {
            self.by_name.push(rank < 2);
            self.items.push(item);
        }
        self.selected = 0;
    }

    fn build_visible_rows(&self, max_rows: usize) -> Vec<MenuRow> {
        if max_rows == 0 {
            return Vec::new();
        }
        if self.items.is_empty() {
            return vec![MenuRow::Empty(format!(
                "No commands matching '/{}'",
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

        let mut rows = Vec::with_capacity(window_len + 2);
        let mut last_group: Option<&CommandGroup> = None;
        for idx in start..end {
            let item = &self.items[idx];
            if last_group != Some(&item.group) && rows.len() + 1 < max_rows {
                let label = match &item.group {
                    CommandGroup::Backmux => format!(
                        "Backmux commands ({}/{}) · Tab complete · Enter run · Esc close",
                        self.selected + 1,
                        total
                    ),
                    CommandGroup::Harness(h) => format!("{h} commands"),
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

fn match_rank(name: &str, description: &str, query_lower: &str) -> Option<u8> {
    if query_lower.is_empty() {
        return Some(0);
    }
    let name_lower = name.to_ascii_lowercase();
    if name_lower.starts_with(query_lower) {
        return Some(0);
    }
    if name_lower.contains(query_lower) {
        return Some(1);
    }
    if description.to_ascii_lowercase().contains(query_lower) {
        return Some(2);
    }
    None
}

/// Renders the `/` command menu into `area` above the top horizontal rule.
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
                let mut spans = vec![
                    Span::styled(marker, desc_style),
                    Span::styled(format!("{:<12}", item.slash_name), name_style),
                    Span::raw(" "),
                    Span::styled(item.description.clone(), desc_style),
                ];
                if !item.usage.is_empty() {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(
                        item.usage.clone(),
                        Style::default().fg(Color::DarkGray),
                    ));
                }
                lines.push(Line::from(spans));
            }
        }
    }

    frame.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_on_leading_slash_and_filters_as_user_types() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&[String::new()]);
        assert!(!menu.is_open());

        menu.sync_from_input(&["/".to_string()]);
        assert!(menu.is_open());
        assert_eq!(menu.items().len(), BACKMUX_COMMANDS.len());

        menu.sync_from_input(&["/li".to_string()]);
        assert!(menu.is_open());
        assert_eq!(menu.selected_item().unwrap().slash_name, "/list");

        // Adding a space closes the command-name menu so user can type arguments.
        menu.sync_from_input(&["/list ".to_string()]);
        assert!(!menu.is_open());
    }

    #[test]
    fn a_whole_or_hidden_name_is_not_taken_by_a_description_match() {
        let mut menu = CommandMenu::new();
        menu.set_hide_agent_commands(true);
        menu.sync_from_input(&["/agent".to_string()]);
        assert!(
            menu.items().iter().all(|i| i.slash_name != "/wizard"),
            "a whole name matches no description: {:?}",
            menu.items()
        );
        assert!(!menu.enter_takes_selection());
        menu.sync_from_input(&["/agen".to_string()]);
        assert!(!menu.enter_takes_selection(), "only a description matches /agen");
        menu.sync_from_input(&["/li".to_string()]);
        assert!(menu.enter_takes_selection());
        menu.sync_from_input(&["/list".to_string()]);
        assert!(!menu.enter_takes_selection(), "a whole name runs as typed");
        menu.sync_from_input(&["/bogus".to_string()]);
        assert!(!menu.enter_takes_selection());
    }

    #[test]
    fn agent_commands_hide_while_agent_features_are_off() {
        let mut menu = CommandMenu::new();
        menu.set_hide_agent_commands(true);
        menu.sync_from_input(&["/".to_string()]);
        let names: Vec<_> = menu.items().iter().map(|i| i.slash_name.as_str()).collect();
        assert!(!names.contains(&"/mcp") && !names.contains(&"/acp"));
        assert!(names.contains(&"/wizard") && names.contains(&"/list"));
        menu.set_hide_agent_commands(false);
        assert!(menu.items().iter().any(|i| i.slash_name == "/mcp"));
    }

    #[test]
    fn navigation_wraps_and_tab_completion_adds_space_when_args_required() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&["/in".to_string()]);
        assert!(menu.items().len() >= 2);
        let first = menu.selected_item().unwrap().slash_name.clone();
        menu.select_next();
        let second = menu.selected_item().unwrap().slash_name.clone();
        assert_ne!(first, second);
        menu.select_prev();
        assert_eq!(menu.selected_item().unwrap().slash_name, first);

        // /info requires args -> completion ends with trailing space.
        menu.sync_from_input(&["/info".to_string()]);
        assert_eq!(menu.selected_item().unwrap().completion_text(), "/info ");

        // /list does not require args -> completion has no trailing space.
        menu.sync_from_input(&["/list".to_string()]);
        assert_eq!(menu.selected_item().unwrap().completion_text(), "/list");
    }

    #[test]
    fn esc_dismisses_until_leaving_slash_mode() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&["/li".to_string()]);
        assert!(menu.is_open());

        menu.dismiss();
        assert!(!menu.is_open());

        // Still typing under `/` stays dismissed.
        menu.sync_from_input(&["/lis".to_string()]);
        assert!(!menu.is_open());

        // Clearing input resets dismissal; typing `/` opens again.
        menu.sync_from_input(&[String::new()]);
        menu.sync_from_input(&["/".to_string()]);
        assert!(menu.is_open());
    }

    #[test]
    fn harness_commands_appear_in_second_group_after_backmux_commands() {
        let mut menu = CommandMenu::new();
        menu.set_harness_commands(vec![HarnessCommand {
            harness: "claude".into(),
            name: "review".into(),
            description: "Review staged changes".into(),
            usage: "[path]".into(),
        }]);
        menu.sync_from_input(&["/".to_string()]);

        let backmux_count = menu
            .items()
            .iter()
            .filter(|i| i.group == CommandGroup::Backmux)
            .count();
        assert_eq!(backmux_count, BACKMUX_COMMANDS.len());
        let last = menu.items().last().unwrap();
        assert_eq!(last.group, CommandGroup::Harness("claude".into()));
        assert_eq!(last.slash_name, "/claude:review");

        menu.sync_from_input(&["/rev".to_string()]);
        assert_eq!(menu.selected_item().unwrap().slash_name, "/claude:review");
    }
}
