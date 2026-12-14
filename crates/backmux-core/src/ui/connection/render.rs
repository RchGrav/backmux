use super::*;
use crate::ui::format_ui::sanitize_agent_text as clean;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use serde_json::json;

pub(super) fn result(v: &Value) -> String {
    let kind = if v["route"]["offline"] == true {
        "Offline"
    } else {
        "Live"
    };
    let detail = v["stats"]["error"]
        .as_str()
        .or_else(|| v["error"].as_str())
        .unwrap_or_else(|| {
            if v["text"] == true {
                "Reply verified"
            } else {
                "Unexpected reply"
            }
        });
    format!("{kind} · {detail}")
}
fn mark(v: &Value) -> &str {
    match v.as_bool() {
        Some(true) => "yes",
        Some(false) => "no",
        None => "—",
    }
}
fn price(v: Option<f64>) -> String {
    v.map(|x| {
        format!("${:.6}", x)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    })
    .unwrap_or("—".into())
}
fn item(name: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!(" {name:<12}"), Style::default().fg(Color::Gray)),
        Span::raw(clean(&value.into())),
    ])
}
pub(super) fn hint(text: &str) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for (i, group) in text.split("   ").enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        if let Some((key, action)) = group.split_once(' ') {
            spans.push(Span::styled(
                key.to_owned(),
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                format!(" {action}"),
                Style::new().fg(Color::Gray),
            ));
        } else {
            spans.push(Span::raw(group.to_owned()));
        }
    }
    Line::from(spans)
}
impl Browser {
    pub(super) fn tabs(&self) -> Line<'static> {
        let active = |yes| {
            if yes {
                Style::new()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            }
        };
        let mut tabs = vec![Span::styled(" Agents ", active(self.agents()))];
        for (i, p) in self.providers.iter().enumerate() {
            tabs.push(Span::styled(
                format!(" {} ", clean(&p.name)),
                active(!self.agents() && i == self.provider),
            ));
        }
        Line::from(tabs)
    }
    pub(super) fn search_line(&self, width: usize) -> Line<'static> {
        let mut query = self.query();
        while !query.is_empty()
            && crate::ui::input_wrap::display_width(query) > width.saturating_sub(12)
        {
            query = &query[query.chars().next().unwrap().len_utf8()..];
        }
        Line::styled(
            format!(" Search   {query}{}", if self.editing { "▏" } else { "" }),
            Color::Cyan,
        )
    }
    pub(super) fn latest(&self, id: &str) -> Option<&Value> {
        self.history.iter().find(|v| {
            v["id"] == id
                && (self.page != Page::Matrix || v["route"]["offline"] == self.offline_matrix)
                && self.route.as_ref().is_none_or(|r| {
                    v["route"]["model"] == r.model && v["route"]["provider"] == r.provider
                })
        })
    }
    pub fn mouse(&self, e: MouseEvent, current: usize) -> Vec<KeyCode> {
        use KeyCode::*;
        let a = self.area.get();
        if e.row < a.y || e.row >= a.bottom() || e.column < a.x || e.column >= a.right() {
            return vec![];
        }
        match e.kind {
            MouseEventKind::ScrollDown => return vec![Down],
            MouseEventKind::ScrollUp => return vec![Up],
            MouseEventKind::Down(MouseButton::Left) => {}
            _ => return vec![],
        }
        let y = (e.row - a.y) as usize;
        let x = e.column - a.x;
        if self.confirm.is_some() {
            return if y + 1 == a.height as usize {
                match x {
                    1..=9 => vec![Char('y')],
                    13..=22 => vec![Esc],
                    _ => vec![],
                }
            } else {
                vec![]
            };
        }
        if y == 0 && matches!(self.page, Page::Agents | Page::Models) {
            if x < 8 {
                return if self.agents() { vec![] } else { vec![Esc] };
            }
            let mut edge = 8;
            let Some(target) = self
                .providers
                .iter()
                .position(|p| {
                    edge += crate::ui::input_wrap::display_width(&clean(&p.name)) + 2;
                    (x as usize) < edge
                })
                .map(|i| i + 1)
            else {
                return vec![];
            };
            if target <= self.providers.len() {
                return vec![Char('p'), Home]
                    .into_iter()
                    .chain(std::iter::repeat_n(Down, target - 1))
                    .chain([Enter])
                    .collect();
            }
        }
        if self.page == Page::Review {
            if y == a.height.saturating_sub(2) as usize {
                return match x {
                    1..=14 => vec![Char('t')],
                    18..=28 => vec![Char('l')],
                    32..=44 => vec![Enter],
                    _ => vec![],
                };
            }
            return match y {
                1 => vec![Char('a')],
                2 => vec![Char('p')],
                3 => vec![Char('m')],
                4 => vec![Char('k')],
                _ => vec![],
            };
        }
        let (top, start, end) = self.row.get();
        if y < top || y >= end || x >= self.list_width.get() {
            return vec![];
        }
        let target = start + y - top;
        let source = if matches!(self.page, Page::Agents | Page::Matrix) {
            current
        } else {
            self.index
        };
        if source == target {
            return vec![if self.agents() { Char('c') } else { Enter }];
        }
        vec![if source < target { Down } else { Up }; target.abs_diff(source)]
    }
    pub fn lines(
        &self,
        entries: &[&AgentEntry],
        selected: usize,
        width: u16,
        height: usize,
    ) -> Vec<Line<'static>> {
        let accent = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        let selected_style = accent.add_modifier(Modifier::REVERSED);
        let mut head = vec![];
        let mut body = vec![];
        let mut foot = vec![];
        let mut index = 0;
        let entry = entries.get(selected);
        let id = entry.map(|a| a.agent.id.as_str()).unwrap_or_default();
        let title = |s: &str| Line::styled(format!(" {s} "), selected_style);
        let note = if !self.note.is_empty() {
            Some(Line::styled(
                format!(" {}", clean(&self.note)),
                Style::default().fg(Color::Yellow),
            ))
        } else {
            None
        };
        if self.page == Page::Models {
            head.push(self.tabs());
            if self.editing || !self.query().is_empty() {
                head.push(self.search_line(width.into()));
            }
        }
        let mark_row = |s: String, on: bool| {
            Line::styled(
                format!("{}{}", if on { "▸ " } else { "  " }, s),
                if on { accent } else { Style::default() },
            )
        };
        match self.page {
            Page::Agents => unreachable!("agent list has its own layout"),
            Page::Models => {
                index = self.index;
                let rows = self.rows();
                if let Some(m) = rows.get(index) {
                    if height >= 14 && m.name != m.id {
                        foot.push(item("Model", &m.name));
                    }
                    foot.push(Line::styled(
                        format!(
                            " {} in · {} out / 1M tokens",
                            price(m.input_usd_per_million),
                            price(m.output_usd_per_million)
                        ),
                        accent,
                    ));
                    let num = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or("—".into());
                    foot.push(Line::from(format!(
                        " Context {} · Output {}",
                        num(m.context),
                        num(m.max_output)
                    )));
                    if height > 12 {
                        foot.push(Line::from(format!(
                            " Advertised · Tools {} · Vision {} · Reasoning {} · Stream {}",
                            mark(&json!(m.tools)),
                            mark(&json!(m.vision)),
                            mark(&json!(m.reasoning)),
                            mark(&json!(m.streaming))
                        )))
                    }
                }
                let model_col = usize::from(width).saturating_sub(22).clamp(24, 68);
                for (i, m) in rows.iter().enumerate() {
                    let label = if width >= 54 {
                        let id = crate::ui::menu_render::truncate_width(&m.id, model_col);
                        let pad = " ".repeat(model_col.saturating_sub(crate::ui::input_wrap::display_width(&id)));
                        format!(
                            "{id}{pad}  {:>9}  {}",
                            price(m.input_usd_per_million),
                            if m.tools == Some(true) { "tools" } else { "" }
                        )
                    } else {
                        m.id.clone()
                    };
                    body.push(mark_row(label, i == index))
                }
                foot.push(hint(&format!(
                    "t Tools {}   s {}   r Refresh",
                    if self.tools { "on" } else { "all" },
                    if self.cheap { "By price" } else { "By ID" }
                )));
                foot.push(hint("Enter Select   / Search   p Providers   Esc Agents"))
            }
            Page::Review => {
                head.push(title("Connect to an agent"));
                let Some(r) = &self.route else { return head };
                body.push(item(
                    "Agent",
                    entry.map(|a| a.display_name()).unwrap_or("Select an agent"),
                ));
                body.push(item("Provider", &r.provider));
                body.push(item("Model", &r.model));
                let key = self
                    .keys
                    .get(self.key)
                    .map(|(name, mask)| {
                        let cap = (width as usize)
                            .saturating_sub(16 + name.len())
                            .clamp(6, 30);
                        let mask = if mask.chars().count() > cap {
                            format!(
                                "{}{}",
                                "*".repeat(cap - 5),
                                mask.chars()
                                    .skip(mask.chars().count() - 5)
                                    .collect::<String>()
                            )
                        } else {
                            mask.clone()
                        };
                        format!("{name}  {mask}")
                    })
                    .unwrap_or_else(|| "No credential selected".into());
                body.push(item("Credential", key));
                if height >= 12 {
                    body.push(item("Directory", self.cwd.to_string_lossy()));
                    body.push(item("Session", "New · h Resume"))
                }
                body.push(item("Route", harness::method(id)));
                if id == "claude-acp" && height >= 15 && self.note.is_empty() {
                    body.push(item(
                        "Permissions",
                        "Use /mode → Manual if Auto refuses tools.",
                    ));
                }
                if let Some(v) = self.latest(id) {
                    body.push(item("Last test", result(v)));
                    if height >= 13 {
                        body.push(item(
                            "Evidence",
                            format!(
                                "ACP {} · Text {} · Read {} · Edit {} · MCP {}",
                                mark(&v["acp"]),
                                mark(&v["text"]),
                                mark(&v["read"]),
                                mark(&v["edit"]),
                                mark(&v["mcp"])
                            ),
                        ))
                    }
                } else {
                    body.push(item("Last test", "Untested combination"))
                }
                if self.pending.is_none() {
                    if let Some(c) = self.confirm {
                        foot.push(Line::styled(
                            if c == 'l' {
                                format!(" Live test · USD {} budget", self.budget)
                            } else {
                                " Live session · provider charges apply".into()
                            },
                            Style::default().fg(Color::Yellow),
                        ));
                        foot.push(hint("y Confirm   Esc Cancel"));
                    } else {
                        if height >= 13 {
                            foot.push(hint(
                                "a Agent   p Provider   m Model   k Credential   b Budget",
                            ))
                        }
                        foot.push(hint("t Offline test   l Live test   Enter Connect"));
                        foot.push(hint(
                            "o Simulate   i Prepare adapter   v Compatibility   Esc Agents",
                        ))
                    }
                }
            }
            Page::Providers => {
                head.push(title("Inference providers"));
                index = self.index;
                for (i, p) in self.providers.iter().enumerate() {
                    body.push(mark_row(format!("{:<16} {}", p.name, p.base), index == i))
                }
                foot.push(hint("Enter Models   a Add endpoint   Esc Agents"))
            }
            Page::Setup => {
                head.push(title("OpenAI-compatible provider"));
                for (i, n) in ["ID", "Base URL", "Vault name"].iter().enumerate() {
                    body.push(mark_row(
                        format!("{n:<12} {}", self.fields[i]),
                        i == self.field,
                    ))
                }
                foot.push(Line::from(
                    " Use a vault name, never a key. Local endpoints may omit it.",
                ));
                foot.push(hint("Enter Next / Save   Esc Cancel"))
            }
            Page::Budget => {
                head.push(title("Live test budget"));
                body.push(item("USD", &self.budget));
                foot.push(hint("Delete Clear   Enter Apply"))
            }
            Page::Matrix => {
                head.push(title(if self.offline_matrix {
                    "Compatibility · offline"
                } else {
                    "Compatibility · live"
                }));
                index = selected;
                if let Some(r) = &self.route {
                    head.push(item(&r.provider, &r.model))
                }
                head.push(Line::from(
                    " Agent                 ACP  Text Read Edit MCP    Method",
                ));
                for (i, e) in entries.iter().enumerate() {
                    let v = self.latest(&e.agent.id).unwrap_or(&Value::Null);
                    body.push(mark_row(
                        format!(
                            "{:<20.20} {:4} {:4} {:4} {:4} {:4}   {}",
                            clean(e.display_name()),
                            mark(&v["acp"]),
                            mark(&v["text"]),
                            mark(&v["read"]),
                            mark(&v["edit"]),
                            mark(&v["mcp"]),
                            match v["route"]["offline"].as_bool() {
                                Some(true) => "offline",
                                Some(false) => "live",
                                _ => "untested",
                            }
                        ),
                        i == index,
                    ))
                }
                if let Some(v) = self.latest(id) {
                    foot.push(Line::from(format!(" {}", result(v))))
                }
                foot.push(hint(
                    "t Live / offline   Enter Review or retest   Esc Agents",
                ))
            }
            Page::Usage => {
                head.push(title("Recent inference · USD when available"));
                for u in self.usage.iter().take(height) {
                    body.push(Line::from(format!(
                        " {} · {} · {} in · {} out · {}",
                        if u["offline"] == true {
                            "offline"
                        } else {
                            "live"
                        },
                        clean(u["model"].as_str().unwrap_or_default()),
                        u["input"],
                        u["output"],
                        price(u["usd"].as_f64())
                    )))
                }
                foot.push(hint("Esc Agents"))
            }
            Page::Help => {
                head.push(title("Agent connections"));
                for (page, keys) in [
                    (
                        "Agents",
                        "/ Search   Enter Start with agent settings or install",
                    ),
                    ("", "c Review connection   h Resume session"),
                    ("Models", "Tab Next tab   p Providers   / Search"),
                    ("", "t Filter tools   s Sort by price   r Refresh"),
                    ("", "Enter Select model and review connection"),
                    ("Review", "k Change credential   b Set test budget"),
                    ("", "t Offline test   l Paid test   o Simulate"),
                    ("", "Enter Connect live   y Confirm   Esc Cancel"),
                    ("Tests", "v Compatibility   u Usage   — No result"),
                ] {
                    let mut line = hint(keys);
                    line.spans.insert(
                        0,
                        Span::styled(
                            format!(" {page:<9}"),
                            Style::new().add_modifier(Modifier::BOLD),
                        ),
                    );
                    body.push(line);
                }
                foot.push(hint("Esc Back to agents"));
            }
        }
        if self.editing {
            foot = vec![hint("Enter Apply   Esc Clear")]
        }
        if let Some(n) = note {
            foot.insert(0, n)
        }
        if body.is_empty() && self.pending.is_none() {
            body.push(Line::from(" No matching entries."))
        }
        while head.len() + foot.len() >= height && foot.len() > 1 {
            foot.pop();
        }
        let cap = height.saturating_sub(head.len() + foot.len());
        let start = index
            .saturating_sub(cap / 2)
            .min(body.len().saturating_sub(cap));
        self.row
            .set((head.len(), start, head.len() + cap.min(body.len())));
        head.extend(body.into_iter().skip(start).take(cap));
        head.resize(height.saturating_sub(foot.len()), Line::default());
        head.extend(foot);
        head
    }
}
