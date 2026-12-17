//! Inline popup picker for session config options (`/model`, `/mode`,
//! `/options`) and permission policies (`/permissions`).

use crossterm::event::KeyCode;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use super::input_wrap::display_width;
use super::menu_render::truncate_width;

use super::session_config::ConfigOptionSummary;

/// Policy selection used by `/permissions` and `Session`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PolicyChoice {
    #[default]
    Ask,
    AllowAll,
    Named(String),
}

impl PolicyChoice {
    pub fn label(&self) -> String {
        match self {
            Self::Ask => "ask".to_string(),
            Self::AllowAll => "allow-all".to_string(),
            Self::Named(name) => format!("policy: {name}"),
        }
    }
}

/// Summary of one named policy for the `/permissions` picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyPickerItem {
    pub name: String,
    pub allows_any: bool,
    pub allows_all: bool,
    /// A built-in policy with no file of the same name.
    pub builtin: bool,
}

/// Result of handling a key in `ConfigPicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerChoice {
    Stay,
    Close,
    SetConfig {
        option_id: String,
        value: String,
        value_name: String,
    },
    SetPolicy(PolicyChoice),
}

#[derive(Debug, Clone)]
enum PickerView {
    /// Picking one value of a single config option.
    Values {
        option: ConfigOptionSummary,
        selected: usize,
        query: String,
        searching: bool,
        /// When opened from `AllOptions`, Esc returns to the options list.
        parent: Option<Vec<ConfigOptionSummary>>,
    },
    /// Browsing all session config options.
    AllOptions {
        options: Vec<ConfigOptionSummary>,
        selected: usize,
    },
    /// Picking permission mode or named policy.
    Permissions {
        current: PolicyChoice,
        items: Vec<(PolicyChoice, String, String)>,
        selected: usize,
    },
}

const PAGE_STEP: usize = 12;

fn group_key<'a>(value: &'a str, name: &'a str) -> &'a str {
    if let Some((prefix, _)) = value.split_once('/') {
        return prefix;
    }
    if let Some((prefix, _)) = name.split_once('/') {
        return prefix;
    }
    value.split([':', '-', ' ']).next().unwrap_or(value)
}

fn filtered_indices(option: &ConfigOptionSummary, query: &str) -> Vec<usize> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    option
        .values
        .iter()
        .enumerate()
        .filter(|(_, v)| {
            if terms.is_empty() {
                return true;
            }
            let hay_name = v.name.to_ascii_lowercase();
            let hay_val = v.value.to_ascii_lowercase();
            terms
                .iter()
                .all(|t| hay_name.contains(t) || hay_val.contains(t))
        })
        .map(|(i, _)| i)
        .collect()
}

fn group_start(option: &ConfigOptionSummary, visible: &[usize], mut pos: usize) -> usize {
    let g = group_key(&option.values[visible[pos]].value, &option.values[visible[pos]].name);
    while pos > 0 {
        let prev = &option.values[visible[pos - 1]];
        if group_key(&prev.value, &prev.name) == g {
            pos -= 1;
        } else {
            break;
        }
    }
    pos
}

fn jump_group(option: &ConfigOptionSummary, visible: &[usize], cur: usize, forward: bool) -> usize {
    if visible.is_empty() {
        return 0;
    }
    let idx = cur.min(visible.len() - 1);
    let cur_val = &option.values[visible[idx]];
    let cur_group = group_key(&cur_val.value, &cur_val.name);
    if forward {
        visible
            .iter()
            .enumerate()
            .skip(idx + 1)
            .find(|(_, &vi)| {
                let v = &option.values[vi];
                group_key(&v.value, &v.name) != cur_group
            })
            .map_or(0, |(pos, _)| pos)
    } else {
        let start = group_start(option, visible, idx);
        if start < idx {
            start
        } else if start == 0 {
            group_start(option, visible, visible.len() - 1)
        } else {
            group_start(option, visible, start - 1)
        }
    }
}

/// Inline popup selector shown above the top input rule.
#[derive(Debug, Clone)]
pub struct ConfigPicker {
    view: PickerView,
}

fn fit_column(s: &str, width: usize) -> String {
    let mut out = truncate_width(s, width);
    out.push_str(&" ".repeat(width.saturating_sub(display_width(&out))));
    out
}

impl ConfigPicker {
    /// Opens a value picker for one config option (e.g., `/model` or `/mode`).
    pub fn for_option(option: ConfigOptionSummary) -> Self {
        let selected = option
            .current_value
            .as_deref()
            .and_then(|cur| option.values.iter().position(|v| v.value == cur))
            .unwrap_or(0);
        Self {
            view: PickerView::Values {
                option,
                selected,
                query: String::new(),
                searching: false,
                parent: None,
            },
        }
    }

    /// Opens an options browser listing all config options (for `/options`).
    pub fn all_options(options: Vec<ConfigOptionSummary>) -> Self {
        Self {
            view: PickerView::AllOptions {
                options,
                selected: 0,
            },
        }
    }

    /// Opens the `/permissions` picker (`ask`, `allow-all`, and named policies).
    pub fn permissions(
        current: &PolicyChoice,
        policies: Vec<PolicyPickerItem>,
    ) -> Self {
        let mut items = vec![
            (
                PolicyChoice::Ask,
                "ask".to_string(),
                "Show permission requests".to_string(),
            ),
            (
                PolicyChoice::AllowAll,
                "allow-all".to_string(),
                "Allow every tool call".to_string(),
            ),
        ];
        for pol in policies {
            let desc = if pol.builtin {
                match pol.name.as_str() {
                    "default" => "Default policy: auto-approve tool calls".to_string(),
                    "ask" => "Built-in policy: ask before tool calls".to_string(),
                    "system" => "Built-in policy: system administration".to_string(),
                    _ => "Built-in policy".to_string(),
                }
            } else {
                format!("Policy ~/.config/backmux/policies/{}.txt", pol.name)
            };
            items.push((PolicyChoice::Named(pol.name.clone()), pol.name, desc));
        }
        let selected = items
            .iter()
            .position(|(choice, _, _)| choice == current)
            .unwrap_or(0);
        Self {
            view: PickerView::Permissions {
                current: current.clone(),
                items,
                selected,
            },
        }
    }

    pub fn handle_key(&mut self, code: KeyCode) -> PickerChoice {
        match &mut self.view {
            PickerView::Values {
                option,
                selected,
                query,
                searching,
                parent,
            } => {
                let visible = filtered_indices(option, query);
                let len = visible.len();
                if *selected >= len && len > 0 {
                    *selected = len - 1;
                }
                if *searching {
                    match code {
                        KeyCode::Esc => {
                            if !query.is_empty() {
                                query.clear();
                                *selected = 0;
                            }
                            *searching = false;
                            return PickerChoice::Stay;
                        }
                        KeyCode::Backspace => {
                            query.pop();
                            *selected = 0;
                            return PickerChoice::Stay;
                        }
                        KeyCode::Char(c) if !c.is_control() => {
                            query.push(c);
                            *selected = 0;
                            return PickerChoice::Stay;
                        }
                        KeyCode::Enter => {
                            if let Some(&orig) = visible.get(*selected) {
                                let val = &option.values[orig];
                                return PickerChoice::SetConfig {
                                    option_id: option.id.clone(),
                                    value: val.value.clone(),
                                    value_name: val.name.clone(),
                                };
                            }
                            *searching = false;
                            return PickerChoice::Stay;
                        }
                        KeyCode::Up if len > 0 => {
                            *selected = selected.checked_sub(1).unwrap_or(len - 1);
                            return PickerChoice::Stay;
                        }
                        KeyCode::Down if len > 0 => {
                            *selected = (*selected + 1) % len;
                            return PickerChoice::Stay;
                        }
                        KeyCode::PageUp if len > 0 => {
                            *selected = selected.saturating_sub(PAGE_STEP);
                            return PickerChoice::Stay;
                        }
                        KeyCode::PageDown if len > 0 => {
                            *selected = (*selected + PAGE_STEP).min(len - 1);
                            return PickerChoice::Stay;
                        }
                        _ => return PickerChoice::Stay,
                    }
                }
                match code {
                    KeyCode::Char('/') => {
                        *searching = true;
                        PickerChoice::Stay
                    }
                    KeyCode::Up | KeyCode::Char('k') if len > 0 => {
                        *selected = selected.checked_sub(1).unwrap_or(len - 1);
                        PickerChoice::Stay
                    }
                    KeyCode::Down | KeyCode::Char('j') if len > 0 => {
                        *selected = (*selected + 1) % len;
                        PickerChoice::Stay
                    }
                    KeyCode::PageUp if len > 0 => {
                        *selected = selected.saturating_sub(PAGE_STEP);
                        PickerChoice::Stay
                    }
                    KeyCode::PageDown if len > 0 => {
                        *selected = (*selected + PAGE_STEP).min(len - 1);
                        PickerChoice::Stay
                    }
                    KeyCode::Home if len > 0 => {
                        *selected = 0;
                        PickerChoice::Stay
                    }
                    KeyCode::End if len > 0 => {
                        *selected = len - 1;
                        PickerChoice::Stay
                    }
                    KeyCode::Char(']') | KeyCode::Right if len > 0 => {
                        *selected = jump_group(option, &visible, *selected, true);
                        PickerChoice::Stay
                    }
                    KeyCode::Char('[') | KeyCode::Left if len > 0 => {
                        *selected = jump_group(option, &visible, *selected, false);
                        PickerChoice::Stay
                    }
                    KeyCode::Enter => {
                        let Some(&orig) = visible.get(*selected) else {
                            return PickerChoice::Close;
                        };
                        let val = &option.values[orig];
                        PickerChoice::SetConfig {
                            option_id: option.id.clone(),
                            value: val.value.clone(),
                            value_name: val.name.clone(),
                        }
                    }
                    KeyCode::Esc => {
                        if !query.is_empty() {
                            query.clear();
                            *selected = 0;
                            PickerChoice::Stay
                        } else if let Some(opts) = parent.take() {
                            let idx = opts
                                .iter()
                                .position(|o| o.id == option.id)
                                .unwrap_or(0);
                            self.view = PickerView::AllOptions {
                                options: opts,
                                selected: idx,
                            };
                            PickerChoice::Stay
                        } else {
                            PickerChoice::Close
                        }
                    }
                    _ => PickerChoice::Stay,
                }
            }
            PickerView::AllOptions { options, selected } => {
                let len = options.len();
                match code {
                    KeyCode::Up | KeyCode::Char('k') if len > 0 => {
                        *selected = selected.checked_sub(1).unwrap_or(len - 1);
                        PickerChoice::Stay
                    }
                    KeyCode::Down | KeyCode::Char('j') if len > 0 => {
                        *selected = (*selected + 1) % len;
                        PickerChoice::Stay
                    }
                    KeyCode::Enter => {
                        let Some(opt) = options.get(*selected).cloned() else {
                            return PickerChoice::Close;
                        };
                        let parent = options.clone();
                        let val_idx = opt
                            .current_value
                            .as_deref()
                            .and_then(|cur| opt.values.iter().position(|v| v.value == cur))
                            .unwrap_or(0);
                        self.view = PickerView::Values {
                            option: opt,
                            selected: val_idx,
                            query: String::new(),
                            searching: false,
                            parent: Some(parent),
                        };
                        PickerChoice::Stay
                    }
                    KeyCode::Esc => PickerChoice::Close,
                    _ => PickerChoice::Stay,
                }
            }
            PickerView::Permissions {
                items, selected, ..
            } => {
                let len = items.len();
                match code {
                    KeyCode::Up | KeyCode::Char('k') if len > 0 => {
                        *selected = selected.checked_sub(1).unwrap_or(len - 1);
                        PickerChoice::Stay
                    }
                    KeyCode::Down | KeyCode::Char('j') if len > 0 => {
                        *selected = (*selected + 1) % len;
                        PickerChoice::Stay
                    }
                    KeyCode::Enter => items
                        .get(*selected)
                        .map(|(choice, _, _)| PickerChoice::SetPolicy(choice.clone()))
                        .unwrap_or(PickerChoice::Close),
                    KeyCode::Esc => PickerChoice::Close,
                    _ => PickerChoice::Stay,
                }
            }
        }
    }

    pub(super) fn panel(&self, width: u16) -> super::selection::Selection {
        let selected = match self.view {
            PickerView::Values { selected, .. }
            | PickerView::AllOptions { selected, .. }
            | PickerView::Permissions { selected, .. } => selected,
        };
        let mut lines = self.lines(18, width as usize);
        if width < 56 {
            let hint = match self.view {
                PickerView::Values { parent: Some(_), .. } => "Enter Choose · Esc Back",
                PickerView::AllOptions { .. } => "Enter Open · Esc Close",
                _ => "Enter Apply · Esc Close",
            };
            *lines.last_mut().unwrap() = super::format_ui::styled_key_hints(hint, " · ");
        }
        let count = lines.len().saturating_sub(2);
        let panel=super::selection::Selection::single_rows(lines, 1..count + 1, selected.min(17), 1);
        if matches!(self.view,PickerView::AllOptions {..}) {panel.open_on_click()} else {panel}
    }

    pub fn lines(&self, max_items: usize, max_width: usize) -> Vec<Line<'static>> {
        let dim = Style::default().fg(Color::DarkGray);
        let bold = Style::default().add_modifier(Modifier::BOLD);
        let sel_style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);

        let (title, footer, selected, rows): (String, &str, usize, Vec<(String, String, bool)>) =
            match &self.view {
                PickerView::Values {
                    option,
                    selected,
                    query,
                    searching,
                    parent,
                } => {
                    let visible = filtered_indices(option, query);
                    let total = option.values.len();
                    let cur_sel = (*selected).min(visible.len().saturating_sub(1));
                    let rows: Vec<(String, String, bool)> = visible
                        .iter()
                        .map(|&i| {
                            let v = &option.values[i];
                            let active = option.current_value.as_deref() == Some(v.value.as_str());
                            let detail = if v.name == v.value {
                                String::new()
                            } else {
                                v.value.clone()
                            };
                            (v.name.clone(), detail, active)
                        })
                        .collect();
                    let group = visible
                        .get(cur_sel)
                        .map(|&i| group_key(&option.values[i].value, &option.values[i].name))
                        .unwrap_or("");
                    let title = if *searching || !query.is_empty() {
                        let cursor = if *searching { "▏" } else { "" };
                        format!(
                            "{}  /{query}{cursor}  ({}/{total})",
                            option.name,
                            visible.len()
                        )
                    } else if total > 18 && !group.is_empty() {
                        format!(
                            "{}  ({}/{total} · {group})",
                            option.name,
                            cur_sel + 1
                        )
                    } else if total > 18 {
                        format!("{}  ({}/{total})", option.name, cur_sel + 1)
                    } else {
                        option.name.clone()
                    };
                    let hint = if *searching {
                        "Type to filter · PgUp/PgDn Move · Enter Choose · Esc Clear"
                    } else if total > 18 {
                        if parent.is_some() {
                            "PgUp/PgDn Page · [/] Group · / Search · Enter Choose · Esc Back"
                        } else {
                            "PgUp/PgDn Page · [/] Group · / Search · Enter Choose · Esc Close"
                        }
                    } else if parent.is_some() {
                        "Up/Down Select · Enter Choose · Esc Back"
                    } else {
                        "Up/Down Select · Enter Choose · Esc Close"
                    };
                    (title, hint, cur_sel, rows)
                }
                PickerView::AllOptions { options, selected } => {
                    let rows = options
                        .iter()
                        .map(|o| {
                            let cur = o
                                .current_name
                                .clone()
                                .or_else(|| o.current_value.clone())
                                .unwrap_or_else(|| "unset".to_string());
                            (o.name.clone(), cur, false)
                        })
                        .collect();
                    (
                        "Session options".to_string(),
                        "Up/Down Select · Enter Open · Esc Close",
                        *selected,
                        rows,
                    )
                }
                PickerView::Permissions {
                    current,
                    items,
                    selected,
                } => {
                    let rows = items
                        .iter()
                        .map(|(choice, label, desc)| {
                            (label.clone(), desc.clone(), choice == current)
                        })
                        .collect();
                    (
                        "Permissions".to_string(),
                        "Up/Down Select · Enter Apply · Esc Close",
                        *selected,
                        rows,
                    )
                }
            };

        let longest = rows.iter().map(|(l, _, _)| display_width(l)).max().unwrap_or(0);
        let has_detail = rows.iter().any(|(_, d, _)| !d.is_empty());
        let col_w = if has_detail {
            let cap = if max_width > 0 {
                max_width.saturating_sub(22).clamp(12, 48)
            } else {
                48
            };
            longest.clamp(12, cap)
        } else if max_width > 0 {
            longest.min(max_width.saturating_sub(4).max(1))
        } else {
            longest
        };

        let mut out = vec![Line::from(Span::styled(title, bold))];
        let visible = max_items.max(1);
        let start = if rows.len() > visible && selected >= visible {
            (selected + 1 - visible).min(rows.len() - visible)
        } else {
            0
        };
        for (idx, (label, detail, active)) in rows.iter().enumerate().skip(start).take(visible) {
            let mark = if *active { "✓" } else { " " };
            let prefix = if idx == selected { "▸ " } else { "  " };
            let fitted = fit_column(label, col_w);
            let mut spans = vec![Span::styled(
                format!("{prefix}{mark} {fitted}"),
                if idx == selected { sel_style } else { Style::default() },
            )];
            if !detail.is_empty() {
                let detail=super::format_ui::sanitize_agent_text(detail).replace('\n'," ");
                spans.push(Span::styled(format!("  {detail}"), dim));
            }
            out.push(Line::from(spans));
        }
        out.push(super::format_ui::styled_key_hints(footer, " · "));
        out
    }
}
