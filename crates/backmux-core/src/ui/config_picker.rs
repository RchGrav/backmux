//! Inline popup picker for session config options (`/model`, `/mode`,
//! `/options`) and permission policies (`/permissions`).

use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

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
    /// The policy sets `sandbox off`, so its `allow` rules still allow on an
    /// unsandboxed agent.
    pub sandbox_off: bool,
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
        legacy_mode: bool,
    },
    SetPolicy(PolicyChoice),
}

#[derive(Debug, Clone)]
enum PickerView {
    /// Picking one value of a single config option.
    Values {
        option: ConfigOptionSummary,
        selected: usize,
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

/// Inline popup selector shown above the top input rule.
#[derive(Debug, Clone)]
pub struct ConfigPicker {
    view: PickerView,
}

/// Formats `s` into an exact display width (character count), truncating with
/// `…` when longer and right-padding with spaces when shorter.
fn fit_column(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= width {
        let mut out = String::with_capacity(s.len() + (width - count));
        out.push_str(s);
        for _ in 0..(width - count) {
            out.push(' ');
        }
        return out;
    }
    if width == 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(width - 1).collect();
    out.push('…');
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
    /// Only describe sandbox behavior when the broker supplied that state.
    pub fn permissions(
        current: &PolicyChoice,
        sandboxed: Option<bool>,
        policies: Vec<PolicyPickerItem>,
    ) -> Self {
        let allow_desc = if sandboxed.is_none() {
            "Allow every tool call. Sandbox status unknown."
        } else if sandboxed == Some(true) {
            "Allow every tool call (sandboxed)"
        } else {
            "Allows every tool call; this agent is not sandboxed"
        };
        let mut items = vec![
            (
                PolicyChoice::Ask,
                "ask".to_string(),
                "Show permission requests".to_string(),
            ),
            (
                PolicyChoice::AllowAll,
                "allow-all".to_string(),
                allow_desc.to_string(),
            ),
        ];
        for pol in policies {
            let desc = if sandboxed.is_none() {
                "Sandbox status unknown".to_string()
            } else if sandboxed == Some(true) {
                if pol.name == "default" {
                    "Default policy (sandboxed)".to_string()
                } else if pol.builtin {
                    "Built-in policy: allows every tool call".to_string()
                } else {
                    format!("Policy ~/.config/backmux/policies/{}.txt", pol.name)
                }
            } else if pol.sandbox_off && pol.allows_all {
                "Not sandboxed, as this policy sets: every tool call allowed".to_string()
            } else if pol.sandbox_off && pol.allows_any {
                "Not sandboxed, as this policy sets: allow rules allow".to_string()
            } else if pol.allows_all {
                "Not sandboxed: all allow rules ask instead".to_string()
            } else if pol.allows_any {
                "Not sandboxed: allow rules ask instead; deny rules still deny".to_string()
            } else {
                "Not sandboxed: ask/deny rules only (cannot add sandbox)".to_string()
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
                parent,
            } => {
                let len = option.values.len();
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
                        let Some(val) = option.values.get(*selected) else {
                            return PickerChoice::Close;
                        };
                        PickerChoice::SetConfig {
                            option_id: option.id.clone(),
                            value: val.value.clone(),
                            value_name: val.name.clone(),
                            legacy_mode: option.is_legacy_mode,
                        }
                    }
                    KeyCode::Esc => {
                        if let Some(opts) = parent.take() {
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

    pub fn desired_height(&self, max_rows: u16) -> u16 {
        let count = match &self.view {
            PickerView::Values { option, .. } => option.values.len(),
            PickerView::AllOptions { options, .. } => options.len(),
            PickerView::Permissions { items, .. } => items.len(),
        };
        // header (1) + items + footer (1)
        ((count + 2) as u16).min(max_rows)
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
                    parent,
                } => {
                    let rows = option
                        .values
                        .iter()
                        .map(|v| {
                            let active = option.current_value.as_deref() == Some(v.value.as_str());
                            let detail = if v.name == v.value {
                                String::new()
                            } else {
                                v.value.clone()
                            };
                            (v.name.clone(), detail, active)
                        })
                        .collect();
                    let hint = if parent.is_some() {
                        "Up/Down Select · Enter Choose · Esc Back"
                    } else {
                        "Up/Down Select · Enter Choose · Esc Close"
                    };
                    (option.name.clone(), hint, *selected, rows)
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

        let longest = rows.iter().map(|(l, _, _)| l.chars().count()).max().unwrap_or(0);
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
                spans.push(Span::styled(format!("  {detail}"), dim));
            }
            out.push(Line::from(spans));
        }
        out.push(super::format_ui::styled_key_hints(footer, " · "));
        out
    }
}

/// Renders `ConfigPicker` into `area`.
pub fn render_config_picker(frame: &mut Frame<'_>, area: Rect, picker: &ConfigPicker) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let max_items = (area.height as usize).saturating_sub(2).max(1);
    frame.render_widget(
        Paragraph::new(picker.lines(max_items, area.width as usize)),
        area,
    );
}
