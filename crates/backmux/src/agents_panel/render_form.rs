//! Form, masked API key entry, and harness/model sub-picker rendering for the
//! floating Agents toolbar panel.

use crate::changes_inbox::{CellRole, RenderedInbox};

use super::form::{AgentForm, FormFocus};
use super::render::{footer_hints, pad, plain, wrap_prefixed};
use super::AgentsPanel;

impl AgentsPanel {
    pub(super) fn render_form(&self, form: &AgentForm, body_rows: usize, body_cols: usize) -> RenderedInbox {
        match &form.focus {
            FormFocus::EnteringKey { cred_name, draft } => {
                return self.render_key_entry(form, cred_name, draft, body_rows, body_cols);
            }
            FormFocus::PickHarness { query, selected } => {
                return self.render_harness_picker(form, query, *selected, body_rows, body_cols);
            }
            FormFocus::PickModel { query, selected, custom } => {
                return self.render_model_picker(form, query, *selected, *custom, body_rows, body_cols);
            }
            _ => {}
        }
        let title = match (&form.editing_original, &form.source) {
            (Some(old), _) => format!("Agents · Edit {old}"),
            (_, Some(source)) => format!("Agents · Save profile from {source}"),
            _ => "Agents · New Agent".into(),
        };
        let mut rows = vec![
            self.tab_header(),
            plain(CellRole::Accent, format!(" {title}")),
            plain(CellRole::Normal, ""),
        ];
        let editing_name = form.focus == FormFocus::EditingName;
        let h_label = form
            .current_harness()
            .map(|h| {
                let tag = if h.proxy_verified { "Provider" } else { "Agent only" };
                let full = format!("{} ({}) · {tag}", h.display_name, h.id);
                if 15 + full.chars().count() <= body_cols {
                    full
                } else {
                    let short = format!("{} · {tag}", h.display_name);
                    let max_val = body_cols.saturating_sub(15).max(12);
                    if short.chars().count() <= max_val {
                        short
                    } else {
                        let keep = max_val.saturating_sub(tag.len() + 3).max(4);
                        format!("{} · {tag}", pad(&h.display_name, keep).trim_end())
                    }
                }
            })
            .unwrap_or_else(|| "(none)".into());
        let conn_label = match (&form.missing_provider, form.current_provider()) {
            (Some(missing), _) => format!("MISSING provider '{missing}' (←→ to choose)"),
            (None, None) if body_cols >= 62 => {
                "Agent settings (own sign-in, OAuth, or API key)".into()
            }
            (None, None) => "Agent settings (own sign-in or key)".into(),
            (None, Some(ep)) => {
                let full = format!("Proxy via {} ({})", ep.name, ep.base);
                if 15 + full.chars().count() <= body_cols {
                    full
                } else {
                    format!("Proxy via {}", ep.name)
                }
            }
        };
        let mut items: Vec<(&str, String)> = vec![
            ("Name", if editing_name { format!("{}▏", form.name) } else { form.name.clone() }),
            ("Harness", h_label),
            ("Connection", conn_label),
        ];
        if form.provider_idx.is_some() {
            let m_disp = if form.model.is_empty() {
                if body_cols >= 54 {
                    "(press Enter to pick or type model)".into()
                } else {
                    "(Enter to pick model)".into()
                }
            } else {
                form.model.clone()
            };
            items.push(("Model", m_disp));
        }
        items.push(("Global", if form.global { "[x] Start automatically" } else { "[ ] Start automatically" }.into()));
        let action_label = if body_cols >= 74 {
            "[ Save & Launch in new pane ]   (or press s to Save only)"
        } else if body_cols >= 50 {
            "[ Save & Launch ]  (s: Save only)"
        } else {
            "[ Save & Launch ]"
        };
        items.push(("Action", action_label.into()));

        for (i, (label, val)) in items.iter().enumerate() {
            let sel = i == form.field;
            let role = if sel { CellRole::Selected } else { CellRole::Normal };
            let mark = if sel { "▸" } else { " " };
            rows.push(plain(role, format!("{mark} {:<12} {val}", format!("{label}:"))));
        }

        rows.push(plain(CellRole::Normal, ""));
        let wrap_w = body_cols.saturating_sub(2).max(24);
        if let Some(cwd) = &form.cwd {
            rows.push(plain(CellRole::Dim, format!(" Folder     {}", pad(cwd, wrap_w.saturating_sub(12)).trim_end())));
        }
        if let Some(policy) = &form.policy {
            rows.push(plain(CellRole::Dim, format!(" Launch policy   {policy}")));
        }
        if form.global || form.was_global {
            let current = self.global.as_deref().map(super::global::label).unwrap_or("none");
            rows.push(plain(CellRole::Dim, format!(" Current global agent   {current}")));
        }
        if form.provider_idx.is_some() {
            if form.offline {
                rows.push(plain(CellRole::Dim, " Offline simulation"));
            }
            if let Some(budget) = form.budget {
                rows.push(plain(CellRole::Dim, format!(" Budget   {budget}")));
            }
            for line in wrap_prefixed(" API Key:   ", &form.key_status(), wrap_w) {
                rows.push(plain(CellRole::Dim, line));
            }
        }
        for line in wrap_prefixed(" Mechanism: ", &form.mechanism_preview(), wrap_w) {
            rows.push(plain(CellRole::Hunk, line));
        }
        if let Some(note) = &form.note {
            for line in wrap_prefixed(" ", note, wrap_w) {
                rows.push(plain(CellRole::Unread, line));
            }
        }

        while rows.len() + 1 < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        let footer = if editing_name {
            footer_hints(&[("Type", "Edit name"), ("Enter", "Done"), ("Esc", "Cancel")])
        } else if form.provider_credential_name().is_some() {
            if body_cols >= 70 {
                footer_hints(&[
                    ("↑↓", "Field"),
                    ("←→", "Switch"),
                    ("Enter", "Edit/Pick"),
                    ("k", "Set key"),
                    ("s", "Save only"),
                    ("Esc", "Cancel"),
                ])
            } else {
                footer_hints(&[
                    ("Enter", "Pick"),
                    ("k", "Key"),
                    ("s", "Save only"),
                    ("Esc", "Cancel"),
                ])
            }
        } else if body_cols >= 62 {
            footer_hints(&[
                ("↑↓", "Field"),
                ("←→", "Switch"),
                ("Enter", "Edit/Pick"),
                ("s", "Save only"),
                ("Esc", "Cancel"),
            ])
        } else {
            footer_hints(&[
                ("Enter", "Pick"),
                ("s", "Save only"),
                ("Esc", "Cancel"),
            ])
        };
        rows.push(footer);
        RenderedInbox { title, rows }
    }

    fn render_key_entry(
        &self,
        form: &AgentForm,
        cred_name: &str,
        draft: &str,
        body_rows: usize,
        body_cols: usize,
    ) -> RenderedInbox {
        let prefix = format!("  Key ({cred_name}): ");
        let star_limit = body_cols.saturating_sub(prefix.chars().count() + 2).max(8);
        let nstars = draft.chars().count();
        let masked = if nstars > star_limit {
            format!("…{}", "*".repeat(star_limit.saturating_sub(1)))
        } else {
            "*".repeat(nstars)
        };
        let wrap_w = body_cols.saturating_sub(2).max(24);
        let mut rows = vec![
            self.tab_header(),
            plain(CellRole::Accent, format!(" Set API Key for '{cred_name}'")),
            plain(CellRole::Normal, ""),
        ];
        for line in wrap_prefixed(
            " ",
            "Paste or type your provider API key below. It is encrypted in your vault (mode 0600).",
            wrap_w,
        ) {
            rows.push(plain(CellRole::Dim, line));
        }
        rows.push(plain(CellRole::Normal, ""));
        rows.push(plain(CellRole::Selected, format!("{prefix}{masked}▏")));
        if let Some(note) = &form.note {
            rows.push(plain(CellRole::Normal, ""));
            for line in wrap_prefixed(" ", note, wrap_w) {
                rows.push(plain(CellRole::Unread, line));
            }
        }
        while rows.len() + 1 < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        rows.push(footer_hints(&[
            ("Paste/Type", "Masked"),
            ("Ctrl-U", "Clear"),
            ("Enter", "Save key"),
            ("Esc", "Cancel"),
        ]));
        RenderedInbox {
            title: format!("Agents · API Key ({cred_name})"),
            rows,
        }
    }

    fn render_harness_picker(
        &self,
        form: &AgentForm,
        query: &str,
        selected: usize,
        body_rows: usize,
        body_cols: usize,
    ) -> RenderedInbox {
        let filtered = form.filtered_harnesses(query);
        let mut rows = vec![
            self.tab_header(),
            plain(
                CellRole::Accent,
                format!(" Choose Harness   /{query}▏   ({}/{})", filtered.len(), form.harnesses.len()),
            ),
        ];
        let vp = body_rows.saturating_sub(4).max(1);
        let sel = selected.min(filtered.len().saturating_sub(1));
        let start = if filtered.len() > vp && sel >= vp {
            (sel + 1 - vp).min(filtered.len() - vp)
        } else {
            0
        };
        let w = body_cols.max(40);
        for (pos, (_, h)) in filtered.iter().enumerate().skip(start).take(vp) {
            let role = if pos == sel { CellRole::Selected } else { CellRole::Normal };
            let mark = if pos == sel { "▸" } else { " " };
            let cap = if h.proxy_verified { "Provider  " } else { "Agent only" };
            let line = if w >= 66 {
                format!(
                    "{mark} {}{cap}  {}{}",
                    pad(&h.display_name, 20),
                    pad(&h.status, 14),
                    pad(&h.id, w.saturating_sub(49).max(10))
                )
            } else {
                let name_w = 16.min(w.saturating_sub(24).max(10));
                let stat_w = w.saturating_sub(name_w + 15).max(8);
                format!(
                    "{mark} {}{cap} {}",
                    pad(&h.display_name, name_w),
                    pad(&h.status, stat_w)
                )
            };
            rows.push(plain(role, line));
        }
        while rows.len() + 2 < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        let hint = if let Some((_, h)) = filtered.get(sel) {
            if h.summary.chars().count() + 2 <= body_cols {
                format!(" {}", h.summary)
            } else if h.proxy_verified {
                " Provider or agent's own sign-in/key.".into()
            } else {
                " Uses agent's own sign-in or API key.".into()
            }
        } else {
            " No matching harnesses.".into()
        };
        rows.push(plain(CellRole::Dim, hint));
        rows.push(if w >= 52 {
            footer_hints(&[
                ("Type", "Search"),
                ("↑↓/PgUp/PgDn", "Move"),
                ("Enter", "Select"),
                ("Esc", "Back"),
            ])
        } else {
            footer_hints(&[("Type", "Find"), ("Enter", "Select"), ("Esc", "Back")])
        });
        RenderedInbox {
            title: "Agents · Choose Harness".into(),
            rows,
        }
    }

    fn render_model_picker(
        &self,
        form: &AgentForm,
        query: &str,
        selected: usize,
        custom: bool,
        body_rows: usize,
        body_cols: usize,
    ) -> RenderedInbox {
        let pname = form.current_provider().map_or("provider", |p| p.name.as_str());
        if custom || form.models.is_empty() {
            let mut rows = vec![
                self.tab_header(),
                plain(CellRole::Accent, format!(" Enter model ID for {pname}")),
            ];
            let wrap_w = body_cols.saturating_sub(2).max(24);
            if form.catalog_loading {
                rows.push(plain(
                    CellRole::Dim,
                    format!(" Fetching model catalog from {pname}… (or type a model ID below):"),
                ));
            } else if let Some(err) = &form.catalog_error {
                for line in wrap_prefixed(
                    " ",
                    &format!("Catalog unavailable ({err}). Press Ctrl-R to retry, or type a model ID:"),
                    wrap_w,
                ) {
                    rows.push(plain(CellRole::Unread, line));
                }
            } else {
                rows.push(plain(
                    CellRole::Dim,
                    " Type a custom model ID below (or press Ctrl-R to fetch catalog):",
                ));
            }
            rows.push(plain(CellRole::Selected, format!("  Model ID: {query}▏")));
            while rows.len() + 1 < body_rows {
                rows.push(plain(CellRole::Normal, ""));
            }
            rows.push(footer_hints(&[
                ("Enter", "Use model"),
                ("Ctrl-R", "Fetch"),
                ("Esc", "Back"),
            ]));
            return RenderedInbox {
                title: format!("Agents · {pname} Model"),
                rows,
            };
        }
        let filtered = form.filtered_models(query);
        let mut rows = vec![
            self.tab_header(),
            plain(
                CellRole::Accent,
                format!(" Choose {pname} Model   /{query}▏   ({}/{})", filtered.len(), form.models.len()),
            ),
        ];
        let vp = body_rows.saturating_sub(4).max(1);
        let sel = selected.min(filtered.len().saturating_sub(1));
        let start = if filtered.len() > vp && sel >= vp {
            (sel + 1 - vp).min(filtered.len() - vp)
        } else {
            0
        };
        let id_w = body_cols.saturating_sub(24).clamp(24, 56);
        for (pos, m) in filtered.iter().enumerate().skip(start).take(vp) {
            let role = if pos == sel { CellRole::Selected } else { CellRole::Normal };
            let mark = if pos == sel { "▸" } else { " " };
            let price = m
                .input_usd_per_million
                .map(|p| format!("${p:.2}/1M"))
                .unwrap_or_else(|| "—".into());
            let tools = if m.tools == Some(true) { "tools" } else { "" };
            rows.push(plain(
                role,
                format!("{mark} {} {:>10}  {tools}", pad(&m.id, id_w), price),
            ));
        }
        while rows.len() + 2 < body_rows {
            rows.push(plain(CellRole::Normal, ""));
        }
        rows.push(plain(CellRole::Dim, format!(" {}", form.key_status())));
        rows.push(if body_cols >= 68 {
            footer_hints(&[
                ("Type", "Filter"),
                ("PgUp/PgDn", "Page"),
                ("Ctrl-R", "Refresh"),
                ("Ctrl-T", "Custom ID"),
                ("Enter", "Select"),
                ("Esc", "Back"),
            ])
        } else {
            footer_hints(&[
                ("Type", "Filter"),
                ("Ctrl-R", "Refresh"),
                ("Enter", "Select"),
                ("Esc", "Back"),
            ])
        });
        RenderedInbox {
            title: format!("Agents · {pname} Model"),
            rows,
        }
    }
}
