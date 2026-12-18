use super::{
    render::{hint, mark, result},
    AgentEntry, Browser,
};
use crate::bmux::gateway::harness;
use crate::ui::{
    format_ui::sanitize_agent_text as clean, input_wrap::display_width, menu_render::truncate_width,
};
use crossterm::event::KeyCode::{self, Char, Enter, Esc};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub(super) struct Hit {
    row: usize,
    cols: std::ops::Range<usize>,
    key: KeyCode,
}

fn controls(width: usize, height: usize) -> Vec<&'static str> {
    let mut lines = if width >= 62 {
        vec![
            "a Agent   p Provider   m Model   k Credential   b Budget",
            "t Offline test   l Live test   Enter Connect",
            "o Simulate   i Prepare adapter   v Compatibility   Esc Agents",
        ]
    } else if width >= 41 {
        vec![
            "p Provider   m Model   k Key   b Budget",
            "t Offline   l Live test   Enter Connect",
            "i Cache   o Simulate   ? Help   Esc Back",
        ]
    } else if width >= 29 {
        vec![
            "p Provider   m Model   k Key",
            "t Offline   l Live test",
            "Enter Connect   ? Help   Esc",
        ]
    } else {
        vec!["? Help   k Key", "Enter Connect   Esc"]
    };
    if height < 10 {
        lines = if width >= 29 {
            vec!["Enter Connect   ? Help   Esc"]
        } else {
            vec!["? Help   Esc"]
        };
    }
    lines
}

impl Browser {
    pub(super) fn review_key_at(&self, row: usize, col: usize) -> Option<KeyCode> {
        self.review_hits
            .borrow()
            .iter()
            .find(|h| h.row == row && h.cols.contains(&col))
            .map(|h| h.key)
    }

    fn key_label(&self, width: usize) -> String {
        let Some(route) = &self.route else {
            return String::new();
        };
        let ep = &self.providers[self.provider];
        let Some(name) = route.credential_for(ep) else {
            return "No key".into();
        };
        let Some((_, preview)) = self.keys.iter().find(|(k, _)| k == name) else {
            return "Missing credential".into();
        };
        let source = if ep.credential.as_deref() == Some(name) {
            " · default"
        } else {
            ""
        };
        let name=ep.catalog_variable.as_deref().unwrap_or_else(||crate::acp::provider_keys::by_name(name).map_or("Custom key",|k|k.label));
        let remaining = width.saturating_sub(display_width(name) + display_width(source) + 2);
        if remaining < 6 {
            return format!("{name}{source}");
        }
        let mask = if preview.chars().count() > remaining {
            let tail = preview
                .chars()
                .skip(preview.chars().count() - 5)
                .collect::<String>();
            format!("{}{tail}", "*".repeat(remaining.min(30) - 5))
        } else {
            preview.clone()
        };
        format!("{name}{source}  {mask}")
    }

    fn footer(
        &self,
        agent: Option<&AgentEntry>,
        width: usize,
        height: usize,
        routable: bool,
    ) -> Vec<Line<'static>> {
        let warning = |s: &str| {
            Line::styled(
                truncate_width(&format!(" {}", clean(s)), width),
                Color::Yellow,
            )
        };
        let mut lines = Vec::new();
        let buttons = if !routable {
            lines.push(warning(
                "This harness uses its own sign-in or API key. Press Esc, then Enter on Agents.",
            ));
            vec!["a Change agent   Esc Agents"]
        } else if let Some(c) = self.confirm {
            let who = agent.map(|a| a.display_name()).unwrap_or("agent");
            let route_desc = self
                .route
                .as_ref()
                .map(|r| format!("{} ({})", r.provider, r.model))
                .unwrap_or_else(|| "provider".into());
            let warning_text = if c == 'l' {
                if width >= 54 {
                    format!("Live test {who} via {route_desc} · USD {} budget", self.budget)
                } else {
                    format!("Live test · USD {} budget", self.budget)
                }
            } else if width >= 56 {
                format!("Launch {who} via {route_desc} · provider charges apply")
            } else if width >= 39 {
                "Live session · provider charges apply".into()
            } else {
                "Provider charges apply".into()
            };
            if let Some(ep)=self.providers.get(self.provider).filter(|ep|ep.catalog_variable.is_some()) {
                for s in crate::ui::tool_view::wrap(&format!("Send {} to {}", ep.catalog_variable.as_deref().unwrap(), ep.base),width.saturating_sub(2)) {
                    lines.push(warning(&s));
                }
            }
            lines.push(warning(&warning_text));
            vec![if width >= 23 {
                "y Confirm   Esc Cancel"
            } else {
                "y Yes   Esc No"
            }]
        } else {
            if !self.note.is_empty() {
                let text = clean(&self.note);
                let mut row = String::new();
                for word in text.split_whitespace() {
                    if !row.is_empty() && display_width(&row) + display_width(word) + 2 > width {
                        lines.push(warning(&row));
                        row.clear();
                        if lines.len() >= 2 {
                            break;
                        }
                    }
                    if !row.is_empty() {
                        row.push(' ');
                    }
                    row.push_str(word);
                }
                if !row.is_empty() {
                    lines.push(warning(&row));
                }
            }
            if self.pending.is_some() {
                vec![]
            } else {
                controls(width, height.saturating_sub(lines.len()))
            }
        };
        let head = height.saturating_sub(buttons.len());
        for (i, text) in buttons.iter().enumerate() {
            let mut start = 1;
            for group in text.split("   ") {
                let end = start + display_width(group);
                let name = group.split_whitespace().next().unwrap_or("");
                let key = match name {
                    "Enter" => Enter,
                    "Esc" => Esc,
                    other => Char(other.chars().next().unwrap_or(' ')),
                };
                if end <= width {
                    self.review_hits.borrow_mut().push(Hit {
                        row: head + i,
                        cols: start..end,
                        key,
                    });
                }
                start = end + 3;
            }
            lines.push(hint(text));
        }
        lines
    }

    pub(super) fn review_lines(
        &self,
        agent: Option<&AgentEntry>,
        width: usize,
        height: usize,
    ) -> Vec<Line<'static>> {
        self.review_hits.borrow_mut().clear();
        let Some(r) = &self.route else { return vec![] };
        let id = agent.map(|e| e.agent.id.as_str()).unwrap_or("");
        let routable = id.is_empty() || harness::verified_proxy(id);
        let footer = self.footer(agent, width, height, routable);
        let capacity = height.saturating_sub(footer.len());
        let mut body = Vec::new();
        if capacity >= 6 {
            let style = Style::new()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED);
            body.push(Line::styled(" Review provider launch ", style));
        }
        let col = if width >= 41 { 12 } else { 8 };
        let room = width.saturating_sub(col + 1);
        let mut add = |name: &str, value: &str, key: Option<char>| {
            if body.len() >= capacity {
                return;
            }
            let line = Line::from(vec![
                Span::styled(format!(" {name:<col$}"), Color::Gray),
                Span::raw(truncate_width(&clean(value), room)),
            ]);
            if let Some(c) = key.filter(|_| self.confirm.is_none() && self.pending.is_none()) {
                self.review_hits.borrow_mut().push(Hit {
                    row: body.len(),
                    cols: 1..line.width(),
                    key: Char(c),
                });
            }
            body.push(line);
        };
        add(
            "Agent",
            agent.map(|a| a.display_name()).unwrap_or("Select an agent"),
            Some('a'),
        );
        add("Provider", &r.provider, Some('p'));
        add("Model", &r.model, Some('m'));
        add(
            if col == 12 { "Credential" } else { "Key" },
            &self.key_label(room),
            Some('k'),
        );
        add("Session", "New · temporary home", None);
        if let Some(ep) = self.providers.get(self.provider) {
            add("URL", &ep.base, Some('p'));
        }
        add(
            if col == 12 { "Proxy" } else { "Mode" },
            harness::proxy_summary(id),
            None,
        );
        let latest = self.latest(id);
        add(
            if col == 12 { "Last test" } else { "Test" },
            &latest
                .map(result)
                .unwrap_or_else(|| "Untested combination".into()),
            Some('v'),
        );
        if let Some(v) = latest {
            add(
                "Checks",
                &format!(
                    "ACP {} · Text {} · Read {} · Edit {} · MCP {}",
                    mark(&v["acp"]),
                    mark(&v["text"]),
                    mark(&v["read"]),
                    mark(&v["edit"]),
                    mark(&v["mcp"])
                ),
                Some('v'),
            );
        }
        if id == "claude-acp" {
            add(
                "Note",
                "Anthropic does not officially support non-Claude models through gateways.",
                None,
            );
        }
        add("History", "h Browse saved sessions", Some('h'));
        add("Folder", &self.cwd.to_string_lossy(), None);
        body.resize(capacity, Line::default());
        body.extend(footer);
        body
    }
}
