//! Interactive `/` and `.` command menus rendered above the input rules.
//!
//! Both menus filter by command-name prefix only (no substring or description
//! matching), with exact matches first. When empty, `/` lists the attached
//! agent's commands, then interface commands, then Backmux CLI commands under
//! their own headings. When filtering by a non-empty prefix, matching entries
//! are sorted by command name so colliding names appear adjacent with the
//! agent's entry immediately before Backmux's. `.` shows Backmux commands only.

pub use super::menu_render::render_command_menu;
use super::menu_render::build_visible_rows;
use super::registry::{is_interface_command, CommandGroup, HarnessCommand, BACKMUX_COMMANDS};
use super::setup::is_agent_command;

/// Leading trigger character that opened the command menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuPrefix {
    #[default]
    Slash,
    Dot,
}

impl MenuPrefix {
    pub(super) fn ch(self) -> char {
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
    /// Creates a closed command menu with no agent commands registered.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the currently attached agent's advertised slash commands.
    pub fn harness_commands(&self) -> &[HarnessCommand] {
        &self.harness_commands
    }

    /// Returns true while the command menu popup is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Returns the filtered menu entries in display order.
    pub fn items(&self) -> &[MenuItem] {
        &self.items
    }

    /// Returns the currently highlighted menu entry, if any.
    pub fn selected_item(&self) -> Option<&MenuItem> {
        self.items.get(self.selected)
    }

    /// Returns the zero-based index of the currently highlighted menu entry.
    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub(super) fn prefix(&self) -> MenuPrefix {
        self.prefix
    }

    pub(super) fn query(&self) -> &str {
        &self.query
    }

    /// Returns true when pressing Enter should accept the highlighted entry.
    pub fn enter_takes_selection(&self) -> bool {
        !self.items.is_empty()
    }

    /// Updates the attached agent's slash commands and refreshes the open menu.
    pub fn set_harness_commands(&mut self, commands: Vec<HarnessCommand>) {
        self.harness_commands = commands;
        if self.open {
            self.rebuild_items();
        }
    }

    /// Hides or shows agent-only commands when `agent-features` is off.
    pub fn set_hide_agent_commands(&mut self, hide: bool) {
        self.hide_agent_commands = hide;
        if self.open {
            self.rebuild_items();
        }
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

    /// Moves the selection up by one entry, wrapping to the last item.
    pub fn select_prev(&mut self) {
        if !self.items.is_empty() {
            self.selected = if self.selected == 0 {
                self.items.len() - 1
            } else {
                self.selected - 1
            };
        }
    }

    /// Moves the selection down by one entry, wrapping to the first item.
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

    /// Returns the number of terminal rows needed to render the open menu.
    pub fn desired_height(&self, max_rows: u16) -> u16 {
        if !self.open || max_rows == 0 {
            return 0;
        }
        let rows = build_visible_rows(self, max_rows as usize).len();
        (rows as u16).min(max_rows)
    }

    fn rebuild_items(&mut self) {
        let q = self.query.to_ascii_lowercase();
        let pfx = self.prefix.ch();
        let include_harness = self.prefix == MenuPrefix::Slash && !self.harness_commands.is_empty();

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
                            source_label: crate::acp::harnesses::harness_label(&cmd.harness).into(),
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

        if q.is_empty() {
            matches.sort_by_key(|(exact_rank, group_order, idx, _)| (*exact_rank, *group_order, *idx));
        } else {
            // Keep interface navigation available when a harness uses the same names.
            matches.sort_by(|a, b| {
                a.0.cmp(&b.0)
                    .then_with(|| a.3.name.to_ascii_lowercase().cmp(&b.3.name.to_ascii_lowercase()))
                    .then_with(|| if matches!(a.3.name.as_str(), "help" | "agent" | "view" | "changes" | "mcp") {
                        b.1.cmp(&a.1)
                    } else {
                        a.1.cmp(&b.1)
                    })
                    .then_with(|| a.2.cmp(&b.2))
            });
        }
        self.items = matches.into_iter().map(|(_, _, _, item)| item).collect();
        self.selected = 0;
    }
}

/// Prefix-only matcher: `Some(0)` for an exact match, `Some(1)` for a prefix
/// match or empty query, `None` otherwise. Never matches substrings or
/// descriptions.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_on_leading_slash_and_filters_as_user_types() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&["/".to_string()]);
        assert!(menu.is_open());
        assert!(!menu.items().is_empty());

        menu.sync_from_input(&["/li".to_string()]);
        assert!(menu.is_open());
        assert!(menu.items().iter().any(|i| i.slash_name == "/list"));

        menu.sync_from_input(&["/list all".to_string()]);
        assert!(!menu.is_open());
    }

    #[test]
    fn navigation_wraps_and_tab_completion_adds_space_when_args_required() {
        let mut menu = CommandMenu::new();
        menu.sync_from_input(&["/".to_string()]);
        let len = menu.items().len();
        assert!(len >= 2);
        assert_eq!(menu.selected_index(), 0);
        menu.select_prev();
        assert_eq!(menu.selected_index(), len - 1);
        menu.select_next();
        assert_eq!(menu.selected_index(), 0);

        menu.sync_from_input(&["/attach".to_string()]);
        let attach = menu.selected_item().expect("attach item");
        assert_eq!(attach.completion_text(), "/attach ");
    }

    #[test]
    fn agent_commands_hide_while_agent_features_are_off() {
        let mut menu = CommandMenu::new();
        menu.set_hide_agent_commands(true);
        menu.sync_from_input(&["/".to_string()]);
        let slash_names: Vec<_> = menu.items().iter().map(|i| i.name.as_str()).collect();
        assert!(!slash_names.contains(&"agent"));
        assert!(!slash_names.contains(&"diff"));
        assert!(!slash_names.contains(&"clear"));

        menu.sync_from_input(&[".".to_string()]);
        let dot_names: Vec<_> = menu.items().iter().map(|i| i.name.as_str()).collect();
        assert!(!dot_names.contains(&"agent"));
        assert!(!dot_names.contains(&"diff"));
        assert!(!dot_names.contains(&"clear"));
    }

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
    fn collisions_place_agent_first_and_backmux_second_on_exact_and_prefix() {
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
                name: "hello".into(),
                description: "Say hello".into(),
                usage: String::new(),
            },
        ]);
        menu.sync_from_input(&["/help".to_string()]);
        assert_eq!(menu.items().len(), 2);
        assert!(menu.items()[1].is_harness && menu.items()[1].source_label == "Claude Code");
        assert!(!menu.items()[0].is_harness && menu.items()[0].source_label == "Backmux");

        menu.sync_from_input(&["/he".to_string()]);
        let help_pos = menu.items().iter().position(|i| i.name == "help" && !i.is_harness).unwrap();
        assert_eq!(menu.items()[help_pos + 1].name, "help");
        assert!(menu.items()[help_pos + 1].is_harness);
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
