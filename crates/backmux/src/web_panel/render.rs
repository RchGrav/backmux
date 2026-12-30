//! Rendering for the checkable Backmux Web & ACME Server panel and `?` help cards.
use super::help_cards::{help_card_for, wrap_lines};
use super::{
    Field, Page, RenderedWeb, Span, WebPanel, ROLE_ACCENT, ROLE_DIM, ROLE_ERR, ROLE_KEY, ROLE_NORMAL,
    ROLE_OK, ROLE_SELECTED, ROLE_WARN,
};
use crate::web::manage::local_base_url;
use crate::web::state::{now_unix, CertSlotStatus};

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else if max <= 3 {
        s.chars().take(max).collect()
    } else {
        let mut out: String = s.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn clip_tail(prefix: &str, path: &str, max: usize) -> String {
    let full = format!("{prefix}{path}");
    if full.chars().count() <= max {
        return full;
    }
    let avail = max.saturating_sub(prefix.chars().count() + 1);
    if avail == 0 {
        return clip(&full, max);
    }
    let chars: Vec<char> = path.chars().collect();
    let tail: String = chars[chars.len().saturating_sub(avail)..].iter().collect();
    format!("{prefix}…{tail}")
}

fn fmt_remaining(secs: u64) -> String {
    if secs >= 86_400 {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3600)
    } else if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else {
        format!("{}m", secs / 60)
    }
}

fn cert_line(label: &str, slot: &CertSlotStatus, max: usize) -> (String, u8) {
    if !slot.enabled {
        return (format!("  {label:<5} off"), ROLE_DIM);
    }
    let exp = slot
        .remaining_secs
        .map(fmt_remaining)
        .unwrap_or_else(|| "pending".into());
    let ari = match (slot.ari_window_start_unix, slot.ari_window_end_unix) {
        (Some(s), Some(_e)) => {
            let delta = s.saturating_sub(now_unix());
            if delta <= 0 {
                " ARI:now".into()
            } else {
                format!(" ARI:{}", fmt_remaining(delta as u64))
            }
        }
        _ => String::new(),
    };
    let last = slot
        .last_result
        .as_deref()
        .map(|r| format!("  last:{r}"))
        .unwrap_or_default();
    let role = if matches!(slot.last_result.as_deref(), Some("ok" | "cached")) {
        ROLE_OK
    } else if slot.last_result.is_some() {
        ROLE_WARN
    } else {
        ROLE_NORMAL
    };
    (clip(&format!("  {label:<5} exp:{exp}{ari}{last}"), max), role)
}

impl WebPanel {
    pub(super) fn tab_bar_text(&self) -> String {
        let mk = |on: bool| if on { "✓" } else { " " };
        let cur = |p: Page, lbl: &str| {
            if self.page == p { format!(">{lbl}<") } else { format!(" {lbl} ") }
        };
        let help = if self.help_mode { "[? ON]" } else { "[?]" };
        format!(
            " {} {} {} {} {}  {help}",
            cur(Page::Local, &format!("[{}] Local", mk(self.config.is_local_enabled()))),
            cur(Page::Proxy, &format!("[{}] Proxy", mk(self.config.is_proxy_enabled()))),
            cur(Page::Remote, &format!("[{}] Remote", mk(self.config.is_remote_enabled()))),
            cur(Page::Advanced, "Advanced"),
            cur(Page::Mcp, "MCP"),
        )
    }

    pub fn render(&mut self, rows: usize, cols: usize) -> RenderedWeb {
        self.last_rows = rows.max(1);
        self.last_cols = cols.max(1);
        let w = cols.max(20);
        let mut out = RenderedWeb {
            title: "Server — Web & ACME".into(),
            title_right: if self.status.running {
                format!("PID {}", self.status.pid.unwrap_or(0))
            } else {
                "Stopped".into()
            },
            cursor_row: -1,
            cursor_col: -1,
            cursor_visible: false,
            ..Default::default()
        };

        let push = |out: &mut RenderedWeb, row: usize, text: String, role: u8| {
            if row < rows {
                out.spans.push(Span { text, role, row: row as u16 });
            }
        };

        // Row 0: Service status + clean URL
        let state_txt = if self.status.running {
            format!("● Running (PID {})", self.status.pid.unwrap_or(0))
        } else {
            "○ Stopped".into()
        };
        let url = if self.status.running {
            self.status.https_addr.as_ref().map(|s| format!("HTTPS on {s}"))
                .unwrap_or_else(|| local_base_url(&self.status, &self.config))
        } else { String::new() };
        push(
            &mut out,
            0,
            clip(&format!(" {state_txt}  {url}"), w),
            if self.status.running { ROLE_OK } else { ROLE_DIM },
        );

        // Row 1: Checkable mode tabs + [?] Help Mode switch
        push(&mut out, 1, clip(&self.tab_bar_text(), w), ROLE_ACCENT);

        // Row 2: Action buttons bar OR concise Help Mode banner
        if self.help_mode {
            push(
                &mut out,
                2,
                clip(" Help mode: click any option for details (? to exit)", w),
                ROLE_WARN,
            );
        } else {
            let btns = if self.status.running {
                " [s] Stop  [R] Restart  [o] Open  [n] Renew  [r] Refresh"
            } else {
                " [s] Start  [o] Open  [?] Help  [r] Refresh"
            };
            push(&mut out, 2, clip(btns, w), ROLE_KEY);
        }

        // Rows 3..: Active page fields (scrolled cleanly on Advanced / short terminals)
        let fields = self.page.fields();
        let reserved_bottom = if rows >= 14 { 4 } else { 1 };
        let list_cap = rows.saturating_sub(3 + reserved_bottom).max(1);
        if self.sel >= fields.len() {
            self.sel = fields.len().saturating_sub(1);
        }
        if self.sel < self.scroll {
            self.scroll = self.sel;
        }
        if self.sel >= self.scroll + list_cap {
            self.scroll = self.sel + 1 - list_cap;
        }
        for (r, (idx, &field)) in (3..).zip(fields.iter().enumerate().skip(self.scroll).take(list_cap)) {
            let selected = idx == self.sel;
            let dimmed = self.field_dimmed(field);
            let mut cursor = 0;
            let val = if field == Field::Password {
                let label = self.password_label();
                cursor = label.chars().count().saturating_sub(1);
                label
            } else if field == Field::TunnelToken && self.editing == Some(field) {
                cursor = self.edit_cursor.min(w.saturating_sub(19));
                "*".repeat(self.edit_buf.chars().count().min(w.saturating_sub(18)))
            } else if self.editing == Some(field) {
                let (visible, col) = self.edit_view(w.saturating_sub(18));
                cursor = col;
                visible
            } else {
                let v = self.field_value(field);
                if v.is_empty() { "(unset)".into() } else { v }
            };
            let prefix = if selected { "▸" } else { " " };
            let note = if dimmed { "  (off)" } else { "" };
            let line = format!("{prefix} {:<15} {val}{note}", field.label());
            let role = if self.editing == Some(field) {
                ROLE_ACCENT
            } else if selected {
                ROLE_SELECTED
            } else if dimmed {
                ROLE_DIM
            } else {
                ROLE_NORMAL
            };
            if self.editing == Some(field) {
                out.cursor_visible = true;
                out.cursor_row = r as i16;
                out.cursor_col = (18 + cursor).min(w.saturating_sub(1)) as i16;
            }
            push(&mut out, r, clip(&line, w), role);
        }

        if self.page == Page::Local && !self.help_mode && rows >= 14 {
            let lan = self.config.lan_addr.is_some();
            let info = if !self.config.is_local_enabled() {
                "Local access is off. Turn on Local mode to connect.".to_string()
            } else if !lan && self.endpoint(Field::LocalAddr).is_ok_and(|a| !crate::web::auth_config::is_loopback_ip(a.ip())) {
                "Enable LAN access for HTTPS or enter 127.0.0.1 for this computer.".into()
            } else {
                let scope = if lan { "LAN" } else { "This computer" };
                format!("{scope}   {}", self.direct_url())
            };
            if !self.status.running || !self.config.is_local_enabled() || !lan {
                push(&mut out, 9, clip(&format!("  {info}"),w), ROLE_ACCENT);
            }
            if rows >= 16 {
                let note = if lan { "  HTTPS uses the Backmux LAN certificate. Use the server IP." }
                    else { "  Turn on LAN access to connect from another device." };
                push(&mut out, 10, clip(note,w),ROLE_NORMAL);
            }
        }

        // Certificate summary & token file path (never secrets)
        if let Some(reason) = self.setup.failure.as_deref().filter(|_| reserved_bottom >= 4) {
            let lines = wrap_lines(&[reason], w.saturating_sub(2));
            for (offset, line) in lines.iter().take(3).enumerate() {
                push(&mut out, rows - 4 + offset, clip(&format!("  {line}"), w), ROLE_ERR);
            }
        } else if reserved_bottom >= 4 && self.page == Page::Mcp {
            for (offset, text) in [
                "  Private: outbound only; web sharing may stay stopped.",
                "  ChatGPT: Add custom MCP server > Tunnel",
                "  Select the associated workspace tunnel.",
            ].into_iter().enumerate() {
                push(&mut out, rows - 4 + offset, clip(text, w), ROLE_DIM);
            }
        } else if reserved_bottom >= 4 {
            let base = rows - 4;
            let active = crate::web::listeners::lan_urls(&self.status, &self.setup.addresses);
            if let Some(url) = active.first() {
                push(&mut out, base, clip(&format!("  Connect   {url}"), w), ROLE_OK);
                if let Some(other) = active.get(1) {
                    push(&mut out, base+1, clip(&format!("            {other}"),w),ROLE_OK);
                }
            } else if self.page != Page::Local {
            let (ip_line, ip_role) = cert_line("IP", &self.status.ip_cert, w);
            push(&mut out, base, ip_line, ip_role);
            let (fq_line, fq_role) = cert_line("FQDN", &self.status.fqdn_cert, w);
            push(&mut out, base + 1, fq_line, fq_role);
            }
            let tok_path = self
                .status
                .operator_token_path
                .clone()
                .unwrap_or_else(|| self.store_dir.join("web/operator.token").display().to_string());
            push(&mut out, base + 2, clip_tail("  Token file: ", &tok_path, w), ROLE_DIM);
        }

        let footer = if self.editing == Some(Field::Password) {
            self.notice.as_deref().unwrap_or(" Minimum 8 characters   Enter Continue   Esc Cancel")
        } else if let Some(msg) = self.notice.as_deref() {
            msg
        } else if reserved_bottom < 4 && self.setup.failure.is_some() {
            self.setup.failure.as_deref().unwrap_or_default()
        } else if self.editing.is_some() {
            " ← → Move   Home/End   Enter Save   Esc Cancel"
        } else if self.help_mode {
            " Click or Enter any option for details  ? Exit help  Esc Close"
        } else {
            " 1-5 Tabs  Space Toggle  Enter Edit  ? Help  s Start/Stop  q Close"
        };
        if rows > 0 {
            let last_role = if self.notice.as_deref().is_some_and(|s| {
                s.contains("fail") || s.contains("Invalid") || s.contains("requires") || s.contains("Set ")
            }) {
                ROLE_ERR
            } else {
                ROLE_DIM
            };
            push(&mut out, rows - 1, clip(footer, w), last_role);
        }
        out
    }

    pub fn render_help_card(&self, max_rows: usize, max_cols: usize) -> Option<RenderedWeb> {
        let field = self.active_help?;
        let card = help_card_for(field);
        let inner_w = max_cols.saturating_sub(4).clamp(24, 74);
        let wrapped = wrap_lines(card.body, inner_w);
        let mut out = RenderedWeb {
            title: card.title.into(),
            title_right: "[×]".into(),
            cursor_row: -1,
            cursor_col: -1,
            cursor_visible: false,
            ..Default::default()
        };
        let cap = max_rows.saturating_sub(1).max(4);
        for (i, line) in wrapped.into_iter().take(cap).enumerate() {
            let role = if matches!(
                line.as_str(),
                "What it does" | "How the On/Off switch behaves" | "How it behaves" | "Security caveat"
            ) {
                ROLE_ACCENT
            } else {
                ROLE_NORMAL
            };
            out.spans.push(Span {
                text: format!(" {line}"),
                role,
                row: i as u16,
            });
        }
        Some(out)
    }
}
