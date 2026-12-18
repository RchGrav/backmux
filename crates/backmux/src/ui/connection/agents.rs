//! The agent list uses the same visible range for painting and click targets.
use super::render::{hint, result};
use super::*;
use crate::acp::harnesses::same_harness_or_id;
use crate::acp::registry::{AgentAvailability, InstallMethod, InstallSource};
use crate::ui::format_ui::sanitize_agent_text as clean;
use crate::ui::input_wrap::display_width;
use crate::ui::menu_render::truncate_width;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Padding, Paragraph, Wrap};
use ratatui::Frame;

fn accent() -> Style {
    Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
}

fn method(m: &InstallMethod) -> &'static str {
    match m {
        InstallMethod::Binary(_) => "binary",
        InstallMethod::Npx(_) => "npx",
        InstallMethod::Uvx(_) => "uvx",
    }
}

fn row(entry: &AgentEntry, selected: bool, default: Option<&str>, col: usize) -> Line<'static> {
    let name = truncate_width(&clean(entry.display_name()), col);
    let style = if selected { accent() } else { Style::default() };
    let mut cells = vec![
        Span::styled(if selected { "▸ " } else { "  " }, style),
        Span::styled(
            format!("{}{}", name, " ".repeat(col + 2 - display_width(&name))),
            style,
        ),
    ];
    let (state, color) = match &entry.availability {
        AgentAvailability::Installed { .. } => ("installed".into(), Color::Green),
        AgentAvailability::InstalledNeedsAdapter { .. } => ("needs adapter".into(), Color::Yellow),
        AgentAvailability::Available(m) => (format!("available · {}", method(m)), Color::Yellow),
        AgentAvailability::Unsupported(_) => ("unsupported".into(), Color::DarkGray),
    };
    cells.push(Span::styled(state, Style::new().fg(color)));
    if default.is_some_and(|d| same_harness_or_id(d, &entry.agent.id)) {
        cells.push(Span::styled(" · default", Style::new().fg(Color::Cyan)));
    }
    Line::from(cells)
}

fn field(label: &str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<12}"), Style::new().fg(Color::Gray)),
        Span::raw(clean(value)),
    ])
}

impl Browser {
    fn details(&self, frame: &mut Frame<'_>, rect: Rect, entry: &AgentEntry) {
        let agent = &entry.agent;
        let source = match &entry.availability {
            AgentAvailability::Installed { source, .. } => match source {
                InstallSource::Cache(_) => "Backmux cache",
                InstallSource::Path(_) => "System path",
                InstallSource::ApprovedPackage => "Approved package",
            },
            AgentAvailability::InstalledNeedsAdapter { .. } => "Downloads its adapter when started",
            AgentAvailability::Available(m) => method(m),
            AgentAvailability::Unsupported(why) => why,
        };
        let mut info = vec![
            Line::styled(clean(entry.display_name()), accent()),
            Line::from(vec![
                Span::styled(clean(&agent.id), Style::new().fg(Color::Gray)),
                Span::styled(
                    format!("   Registry version {}", clean(&agent.version)),
                    Style::new().fg(Color::DarkGray),
                ),
            ]),
            Line::default(),
            field("Source", source),
            field("Enter", "Uses the agent's own sign-in or API key"),
            field("p", "Sign in or use a vault key"),
            field("Proxy", harness::proxy_summary(&agent.id)),
        ];
        if entry.registry_changed() {
            info.push(Line::styled(
                "Registry launch settings changed",
                Style::new().fg(Color::Yellow),
            ));
        }
        if let Some(route) = &self.route {
            info.push(Line::default());
            info.push(Line::styled(
                "Saved provider route (press c to review)",
                accent(),
            ));
            let provider = self
                .providers
                .iter()
                .find(|p| p.id == route.provider)
                .map_or(route.provider.as_str(), |p| p.name.as_str());
            info.push(field("Provider", provider));
            info.push(field("Model", &route.model));
            let last = self
                .latest(&agent.id)
                .map(result)
                .unwrap_or_else(|| "No test for this selection".into());
            info.push(field("Last test", &last));
        }
        if !agent.description.is_empty() {
            info.push(Line::default());
            info.push(Line::from(crate::ui::markdown::render_inline(
                &clean(&agent.description),
                Style::default(),
            )));
        }
        let block = Block::default().padding(Padding::horizontal(2));
        frame.render_widget(
            Paragraph::new(info).block(block).wrap(Wrap { trim: true }),
            rect,
        );
    }

    pub(in crate::ui) fn render_agents(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        entries: &[&AgentEntry],
        selected: usize,
        default: Option<&str>,
    ) {
        let w = area.width as usize;
        let h = area.height as usize;
        let entry = entries.get(selected);
        let wide = w >= 92 && h >= 14 && entry.is_some();
        let split = if wide {
            (w * 42 / 100).clamp(44, 58)
        } else {
            w
        };
        self.list_width.set(split as u16);
        let mut head = vec![self.tabs()];
        let count = entries.len();
        let installed = entries.iter().filter(|e| e.is_installed()).count();
        let available = entries.iter().filter(|e| e.is_available()).count();
        let mut summary = Line::from(vec![
            Span::raw(" Installed "),
            Span::styled(installed.to_string(), Style::new().fg(Color::Green)),
            Span::raw(if w >= 55 {
                "   Available to install "
            } else {
                "   Available "
            }),
            Span::styled(available.to_string(), Style::new().fg(Color::Yellow)),
        ]);
        let pos = format!("  {}/{} ", (selected + 1).min(count), count);
        if summary.width() + pos.len() > w {
            summary = Line::from(" Agents");
        }
        summary.push_span(" ".repeat(w.saturating_sub(summary.width() + pos.len())));
        summary.push_span(Span::styled(pos, accent()));
        if h >= 6 {
            head.push(summary);
        }
        if self.editing || !self.agent_query().is_empty() {
            head.push(self.search_line(w));
        }
        let rule = || Line::styled("─".repeat(w), Style::new().fg(Color::DarkGray));
        if h >= 9 {
            head.push(rule());
        }
        let mut foot = Vec::new();
        if h >= 9 {
            foot.push(rule());
        }
        if !self.note.is_empty() {
            foot.push(Line::styled(
                format!(" {}", clean(&self.note)),
                Style::new().fg(Color::Yellow),
            ));
        }
        if !wide && h >= 12 {
            if let Some(r) = &self.route {
                let selection = format!("{} · {}", r.provider, r.model);
                let prefix = if w >= 58 {
                    " Saved model  "
                } else {
                    " Saved  "
                };
                foot.push(Line::from(vec![
                    Span::styled(prefix, Style::new().fg(Color::Gray)),
                    Span::raw(truncate_width(&selection, w.saturating_sub(prefix.len()))),
                ]));
            }
        }
        if self.editing {
            foot.push(hint("Enter Apply filter   Esc Clear search"));
        } else {
            let enter = match entry.map(|a| &a.availability) {
                None => "",
                Some(AgentAvailability::Installed { .. }) if w >= 66 => {
                    "Enter Use agent settings   "
                }
                Some(AgentAvailability::Installed { .. }) => "Enter Agent settings   ",
                Some(AgentAvailability::InstalledNeedsAdapter { .. }) => "Enter Get adapter   ",
                Some(AgentAvailability::Available(_)) => "Enter Install   ",
                Some(AgentAvailability::Unsupported(_)) => "Enter Show reason   ",
            };
            let proxy_ok = entry.is_some_and(|e| harness::verified_proxy(&e.agent.id));
            let c = if entry.is_none() || !proxy_ok {
                String::new()
            } else if let Some(route) = &self.route {
                if w >= 74 {
                    format!("c Choose provider ({})", clean(&route.provider))
                } else {
                    "c Choose provider".into()
                }
            } else {
                "c Choose provider".into()
            };
            if h >= 7 {
                let more = if w >= 99 {
                    "   v Compatibility   h Resume   u Usage"
                } else {
                    ""
                };
                if entry.is_some() {
                    let text = format!("{enter}{c}{more}");
                    foot.push(hint(if text.len() < w {
                        &text
                    } else {
                        enter.trim_end()
                    }));
                }
            }
            foot.push(hint(if w >= 74 {
                "↑↓ Select   p Sign-in and keys   Tab Models   / Search   ? Help   Esc Close"
            } else if w >= 44 {
                "p Sign-in   / Search   ? Help   Esc Close"
            } else {
                "p Sign-in   ? Help   Esc Close"
            }));
        }
        let top = head.len();
        let cap = h.saturating_sub(top + foot.len());
        let start = selected
            .saturating_sub(cap / 2)
            .min(count.saturating_sub(cap));
        let shown = cap.min(count);
        self.row.set((top, start, top + shown));
        let max_name_cap = if wide { 32 } else { 52 };
        let col = if wide {
            entries
                .iter()
                .map(|e| display_width(&clean(e.display_name())))
                .max()
                .unwrap_or(0)
                .clamp(12, max_name_cap)
                .min(split.saturating_sub(24).max(6))
        } else {
            // In single-column mode, distribute horizontal room cleanly so status badges align on the right.
            split.saturating_sub(24).clamp(12, max_name_cap)
        };
        frame.render_widget(Paragraph::new(head), area);
        if cap > 0 {
            let list = Rect::new(
                area.x,
                area.y + top as u16,
                split.saturating_sub(1) as u16,
                cap as u16,
            );
            let mut rows: Vec<_> = entries
                .iter()
                .enumerate()
                .skip(start)
                .take(cap)
                .map(|(i, e)| row(e, i == selected, default, col))
                .collect();
            if rows.is_empty() {
                rows.push(Line::from(" No matching agents."));
            }
            frame.render_widget(Paragraph::new(rows), list);
            if (wide || count > cap) && split > 0 {
                let len = if count > cap {
                    (cap * cap / count).max(1)
                } else {
                    0
                };
                let y = start * (cap - len) / count.saturating_sub(cap).max(1);
                let bar = (0..cap)
                    .map(|r| {
                        Line::styled(
                            "│",
                            Style::new().fg(if (y..y + len).contains(&r) {
                                Color::Cyan
                            } else {
                                Color::DarkGray
                            }),
                        )
                    })
                    .collect::<Vec<_>>();
                frame.render_widget(
                    Paragraph::new(bar),
                    Rect::new(list.right(), list.y, 1, list.height),
                );
            }
            if wide {
                let rect = Rect::new(
                    area.x + split as u16,
                    list.y,
                    (w - split) as u16,
                    list.height,
                );
                self.details(frame, rect, entry.unwrap());
            }
        }
        let bottom = foot.len().min(h) as u16;
        frame.render_widget(
            Paragraph::new(foot),
            Rect::new(area.x, area.bottom() - bottom, area.width, bottom),
        );
    }
}
