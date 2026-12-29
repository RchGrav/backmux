//! Span renderer for the floating Agents toolbar panel (Agents list, New/Edit
//! form, Harness & Model sub-pickers, and delegated Changes tab).

use crate::agent_registry::harness_label;
use crate::changes_inbox::{CellRole, InboxSpan, RenderedInbox};

use super::matrix::AgentsView;
use super::{AgentsMode, AgentsPanel, PanelTab};

pub(super) fn pad(s: &str, width: usize) -> String {
    let mut out: String = s.chars().take(width).collect();
    let len = out.chars().count();
    if len < width {
        out.push_str(&" ".repeat(width - len));
    } else if width > 0 && out.len() < s.len() {
        out.pop();
        out.push('…');
    }
    out
}

pub(super) fn wrap_prefixed(prefix: &str, text: &str, max_w: usize) -> Vec<String> {
    let limit = max_w.max(32);
    let indent = " ".repeat(prefix.chars().count().min(12));
    let mut lines = Vec::new();
    let mut cur = prefix.to_string();
    for word in text.split_whitespace() {
        let cur_len = cur.chars().count();
        let wlen = word.chars().count();
        let sep = if cur_len > prefix.chars().count() || !lines.is_empty() && cur_len > indent.len() { 1 } else { 0 };
        if sep > 0 && cur_len + sep + wlen > limit {
            lines.push(cur);
            cur = format!("{indent}{word}");
        } else {
            if sep > 0 {
                cur.push(' ');
            }
            cur.push_str(word);
        }
    }
    if !cur.trim().is_empty() {
        lines.push(cur);
    }
    lines
}

pub(super) fn plain(role: CellRole, text: impl Into<String>) -> Vec<InboxSpan> {
    vec![InboxSpan {
        role,
        text: text.into(),
    }]
}

pub(super) fn footer_hints(pairs: &[(&str, &str)]) -> Vec<InboxSpan> {
    let mut spans = vec![InboxSpan {
        role: CellRole::Dim,
        text: " ".into(),
    }];
    for (i, (key, label)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(InboxSpan {
                role: CellRole::Dim,
                text: "  ".into(),
            });
        }
        spans.push(InboxSpan {
            role: CellRole::FooterKey,
            text: (*key).into(),
        });
        spans.push(InboxSpan {
            role: CellRole::Dim,
            text: format!(" {label}"),
        });
    }
    spans
}

impl AgentsPanel {
    pub(super) fn tab_header(&self, cols: usize) -> Vec<InboxSpan> {
        let bar = self.changes.bar_summary();
        let changes_label = if bar.unread_agents > 0 {
            format!(" Changes ●{} ", bar.total_files)
        } else if bar.total_files > 0 {
            format!(" Changes ({}) ", bar.total_files)
        } else {
            " Changes ".into()
        };
        let agents_count = self.list_len();
        let agents_label = if agents_count > 0 && self.view != AgentsView::Leaderboard {
            format!(" Agents ({agents_count}) ")
        } else {
            " Agents ".into()
        };
        let lb_label = if cols < 52 {
            " Rank ".into()
        } else if !self.leaderboard_rows.is_empty() && self.view == AgentsView::Leaderboard {
            format!(" Leaderboard ({}) ", self.leaderboard_rows.len())
        } else {
            " Leaderboard ".into()
        };
        let (a_role, c_role, l_role) = match (self.tab, self.view == AgentsView::Leaderboard) {
            (PanelTab::Changes, _) => (CellRole::TabIdle, CellRole::TabActive, CellRole::TabIdle),
            (PanelTab::Agents, true) => (CellRole::TabIdle, CellRole::TabIdle, CellRole::TabActive),
            (PanelTab::Agents, false) => (CellRole::TabActive, CellRole::TabIdle, CellRole::TabIdle),
        };
        let mut spans = vec![
            InboxSpan { role: CellRole::Dim, text: " ".into() },
            InboxSpan { role: a_role, text: agents_label },
            InboxSpan { role: CellRole::Dim, text: " ".into() },
            InboxSpan { role: c_role, text: changes_label },
            InboxSpan { role: CellRole::Dim, text: " ".into() },
            InboxSpan { role: l_role, text: lb_label },
        ];
        if cols >= 56 {
            spans.push(InboxSpan { role: CellRole::Dim, text: "  Tab/l".into() });
        }
        spans
    }

    pub fn render(&mut self, body_rows: usize, body_cols: usize) -> RenderedInbox {
        let _ = self.poll_worker();
        self.last_render_cols = Some(body_cols);
        if self.tab == PanelTab::Changes {
            let header = self.tab_header(body_cols);
            let mut inner = self.changes.render(body_rows.saturating_sub(1).max(1), body_cols);
            let mut rows = Vec::with_capacity(inner.rows.len() + 1);
            rows.push(header);
            rows.append(&mut inner.rows);
            return RenderedInbox {
                title: format!("Agents · {}", inner.title),
                rows,
            };
        }

        match &self.mode {
            AgentsMode::List => self.render_list(body_rows, body_cols),
            AgentsMode::Rename { old, draft } => self.render_rename(old, draft, body_rows),
            AgentsMode::Form(form) => self.render_form(form, body_rows, body_cols),
        }
    }

    fn render_list(&self, body_rows: usize, body_cols: usize) -> RenderedInbox {
        let mut rows = vec![self.tab_header(body_cols)];
        let w = body_cols.max(40);
        if self.view == AgentsView::Leaderboard {
            return self.render_leaderboard(rows, body_rows, body_cols, w);
        }
        if self.view != AgentsView::Profiles {
            return self.render_matrix(rows, body_rows, body_cols, w);
        }
        let name_w = 18.min(w / 4);
        let harn_w = 18.min(w / 4);
        let stat_w = 8;
        let conn_w = w.saturating_sub(name_w + harn_w + stat_w + 5).max(5);

        rows.push(plain(
            CellRole::Accent,
            format!(
                " {} {} {} {}",
                pad("NAME", name_w),
                pad("HARNESS", harn_w),
                pad("CONNECTION", conn_w),
                pad("STATUS", stat_w)
            ),
        ));

        let total = self.list_len();
        let messages = self.notice.as_deref()
            .map(|note| wrap_prefixed(" ", note, body_cols.saturating_sub(1)))
            .unwrap_or_default();
        let footer_rows = 3 + messages.len();
        let vp = body_rows.saturating_sub(2 + footer_rows).max(1);

        if total == 0 {
            rows.push(plain(CellRole::Normal, ""));
            rows.push(plain(
                CellRole::Normal,
                "  No agents defined or running yet.",
            ));
            rows.push(plain(
                CellRole::Dim,
                "  Press n to define an agent (own settings or Venice/OpenRouter Proxy).",
            ));
            rows.push(plain(
                CellRole::Dim,
                "  Then press Enter to launch it directly in a pane with no extra menus.",
            ));
        } else {
            let start = if total > vp && self.selected >= vp {
                (self.selected + 1 - vp).min(total - vp)
            } else {
                0
            };
            for idx in start..(start + vp).min(total) {
                let sel = idx == self.selected;
                let role = if sel { CellRole::Selected } else { CellRole::Normal };
                let mark = if sel { "▸" } else { " " };
                if idx < self.profiles.len() {
                    let p = &self.profiles[idx];
                    let st = if self.global_profile(&p.name) { "Global" } else if p.keep { "Keep" } else { "Saved" };
                    rows.push(plain(
                        role,
                        format!(
                            "{mark}{} {} {} {}",
                            pad(&p.name, name_w),
                            pad(harness_label(&p.harness), harn_w),
                            pad(&p.connection.summary(), conn_w),
                            pad(st, stat_w)
                        ),
                    ));
                } else if let Some(live) = self.live.get(idx - self.profiles.len()) {
                    rows.push(plain(
                        role,
                        format!(
                            "{mark}{} {} {} {}",
                            pad(&live.profile.name, name_w),
                            pad(harness_label(&live.profile.harness), harn_w),
                            pad(&live.profile.connection.summary(), conn_w),
                            pad("Running", stat_w)
                        ),
                    ));
                } else if let Some(id) = self.registry_default() {
                    rows.push(plain(role, format!(
                        "{mark}{} {} {} Global",
                        pad("Default agent", name_w), pad(harness_label(id), harn_w), pad("Direct (registry default)", conn_w)
                    )));
                }
            }
        }

        while rows.len() + footer_rows < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        for line in messages {
            rows.push(plain(CellRole::Unread, line));
        }
        rows.push(plain(
            CellRole::Dim,
            pad(&format!(" {}", self.selected_mechanism()), body_cols)
                .trim_end()
                .to_string(),
        ));
        rows.push(plain(CellRole::Dim, "─".repeat(w.min(132))));
        let global = if self.selected_global() { "Clear global" } else { "Set global" };
        let operation = if self.selected_global() && self.registry_default().is_some() {
            "Edit"
        } else if body_cols >= 80 {
            "Launch/Open"
        } else {
            "Open"
        };
        let mut keys = vec![("n", "New")];
        if body_cols >= 55 {
            keys.push(("Enter", operation));
        }
        keys.extend([("v", "Pivot"), ("x", "Custom"), ("e", "Edit"), ("g", global)]);
        if body_cols >= 100 {
            keys.push(("l", "Rank"));
        }
        if body_cols >= 114 {
            keys.extend([("r", "Rename"), ("k", "Keep"), ("d", "Delete")]);
        } else if body_cols >= 88 {
            keys.push(("d", "Del"));
        }
        if body_cols >= 94 {
            keys.push(("Tab", "Changes"));
        }
        keys.push(("Esc", "Close"));
        rows.push(footer_hints(&keys));

        RenderedInbox {
            title: match self.global.as_deref() {
                Some(id) => format!("Agents · Global agent {}", super::global::label(id)),
                None => "Agents · No global agent".into(),
            },
            rows,
        }
    }

    fn render_matrix(
        &self,
        mut rows: Vec<Vec<InboxSpan>>,
        body_rows: usize,
        body_cols: usize,
        w: usize,
    ) -> RenderedInbox {
        let by_model = self.view == AgentsView::ByModel;
        let c1_w = 18.min(w / 4);
        let c2_w = 18.min(w / 4);
        let c3_w = w.saturating_sub(c1_w + c2_w + 4).max(8);
        let (h1, h2) = if by_model { ("MODEL", "HARNESS") } else { ("HARNESS", "MODEL") };
        rows.push(plain(
            CellRole::Accent,
            format!(" {} {} {}", pad(h1, c1_w), pad(h2, c2_w), pad("ACCESS / SETTINGS", c3_w)),
        ));
        let messages = self.notice.as_deref()
            .map(|note| wrap_prefixed(" ", note, body_cols.saturating_sub(1)))
            .unwrap_or_default();
        let footer_rows = 3 + messages.len();
        let vp = body_rows.saturating_sub(2 + footer_rows).max(1);
        let total = self.matrix_rows.len();
        if total == 0 {
            rows.push(plain(CellRole::Normal, ""));
            if self.matrix_loading {
                rows.push(plain(CellRole::Dim, "  Loading active accounts and Vault keys…"));
            } else {
                rows.push(plain(CellRole::Normal, "  No activated accounts or Vault keys found."));
                rows.push(plain(CellRole::Dim, "  Sign in to a harness CLI or add a key in Backmux Vault."));
            }
        } else {
            let start = if total > vp && self.selected >= vp {
                (self.selected + 1 - vp).min(total - vp)
            } else {
                0
            };
            for idx in start..(start + vp).min(total) {
                let r = &self.matrix_rows[idx];
                let sel = idx == self.selected;
                let role = if sel { CellRole::Selected } else { CellRole::Normal };
                let mark = if sel { "▸" } else { " " };
                let (v1, v2) = if by_model {
                    (r.model.as_str(), r.harness_name.as_str())
                } else {
                    (r.harness_name.as_str(), r.model.as_str())
                };
                let right = if r.installed {
                    format!("{} · {}", r.access_label, r.settings)
                } else {
                    format!("{} · not on PATH", r.access_label)
                };
                rows.push(plain(
                    role,
                    format!("{mark}{} {} {}", pad(v1, c1_w), pad(v2, c2_w), pad(&right, c3_w)),
                ));
            }
        }
        while rows.len() + footer_rows < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        for line in messages {
            rows.push(plain(CellRole::Unread, line));
        }
        rows.push(plain(
            CellRole::Dim,
            pad(&format!(" View: {} (filtered to active accounts & Vault keys)", self.view.label()), body_cols)
                .trim_end()
                .to_string(),
        ));
        rows.push(plain(CellRole::Dim, "─".repeat(w.min(132))));
        rows.push(footer_hints(&[
            ("Enter", "Launch"),
            ("v", "Pivot"),
            ("x", "Custom"),
            ("Tab", "Changes"),
            ("Esc", "Close"),
        ]));
        RenderedInbox {
            title: format!("Agents · {}", self.view.label()),
            rows,
        }
    }

    fn render_rename(&self, old: &str, draft: &str, body_rows: usize) -> RenderedInbox {
        let cols = self.last_render_cols.unwrap_or(80);
        let mut rows = vec![
            self.tab_header(cols),
            plain(CellRole::Accent, format!(" Rename agent '{old}'")),
            plain(CellRole::Normal, ""),
            plain(CellRole::Selected, format!("  New name: {draft}▏")),
        ];
        while rows.len() + 1 < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        rows.push(footer_hints(&[("Enter", "Save"), ("Esc", "Cancel")]));
        RenderedInbox {
            title: "Agents · Rename".into(),
            rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use crate::bmux::profiles::{self, AgentProfile, ConnectionMode};
    use crate::bmux::providers::Endpoint;

    use super::super::{AgentsMode, AgentsPanel};

    #[test]
    fn list_gutter_clamps_long_rows_and_model_picker_fetches_uncached_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let body = r#"{"data":[{"id":"mock/model-alpha","name":"Alpha"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        Endpoint {
            catalog_variable: None,
            id: "mockp".into(),
            name: "Mock Provider".into(),
            base: format!("http://{addr}/v1"),
            credential: None,
            responses: false,
            messages: false,
        }
        .configure(dir.path())
        .unwrap();
        profiles::upsert_profile(
            dir.path(),
            AgentProfile {
                name: "long-agent".into(),
                harness: "opencode".into(),
                connection: ConnectionMode::Proxy(crate::bmux::gateway::Route {
                    provider: "openrouter".into(),
                    model: "very-long-vendor/very-long-model-name-with-many-segments".into(),
                    ..Default::default()
                }),
                cwd: None,
                policy: None,
                keep: false,
            },
        )
        .unwrap();

        let mut panel = AgentsPanel::new(dir.path().to_path_buf());
        panel.toggle(None, true);
        let rendered = panel.render(22, 80);
        let row_texts: Vec<String> = rendered
            .rows
            .iter()
            .map(|r| r.iter().map(|s| s.text.as_str()).collect())
            .collect();
        for text in &row_texts {
            assert!(text.chars().count() <= 80, "row overflowed 80 cols: {text}");
        }
        assert!(row_texts.iter().any(|r| r.contains(" Saved")), "{row_texts:?}");

        // Open form -> switch harness to opencode or pick mockp provider -> Enter on Model triggers fetch.
        panel.handle_key(b"n", 24, None);
        let AgentsMode::Form(f) = &mut panel.mode else { panic!() };
        f.harness_idx = f.harnesses.iter().position(|h| h.id == "opencode").unwrap_or(0);
        f.provider_idx = f.providers.iter().position(|p| p.id == "mockp");
        f.field = 3;
        panel.handle_key(b"\r", 24, None);
        let wfd = panel.watch_fd();
        let mut pfd = libc::pollfd {
            fd: wfd,
            events: libc::POLLIN,
            revents: 0,
        };
        let mut saw_ready = false;
        while matches!(&panel.mode, AgentsMode::Form(f) if f.catalog_loading) {
            let prc = unsafe { libc::poll(&mut pfd, 1, 5000) };
            assert_eq!(prc, 1, "expected wake pipe readiness on catalog fetch");
            saw_ready |= panel.on_watch_ready();
        }
        assert!(saw_ready, "expected on_watch_ready() to apply catalog fetch");
        let AgentsMode::Form(f) = &panel.mode else { panic!() };
        assert!(!f.catalog_loading);
        assert_eq!(f.models.len(), 1);
        assert_eq!(f.models[0].id, "mock/model-alpha");
        let _ = server.join();
    }
}
