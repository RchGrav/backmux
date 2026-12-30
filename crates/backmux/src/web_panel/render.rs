//! Rendering for the unified Guided & Advanced Server window (`A1`–`A3`),
//! live bound-listener vs client-URL truth, 7-word pairing card, and scrollable
//! secret-scrubbed inline failure diagnostics.
use super::help_cards::{help_card_for, wrap_lines};
use super::{
    Field, GuidedScope, Page, RenderedWeb, RowItem, Span, WebPanel, ROLE_ACCENT, ROLE_DIM,
    ROLE_ERR, ROLE_KEY, ROLE_NORMAL, ROLE_OK, ROLE_SELECTED, ROLE_WARN,
};
use crate::web::discovery::default_friendly_name;
use crate::web::listeners::compute_usable_urls;

pub(super) fn clip(s: &str, max: usize) -> String {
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

impl WebPanel {
    pub(super) fn field_value(&self, field: Field) -> String {
        let onoff = |b: bool| if b { "[x] on" } else { "[ ] off" }.to_string();
        match field {
            f if super::mcp::FIELDS.contains(&f) => self.mcp_field_value(f),
            Field::Mode => if self.page == Page::Guided {
                "Guided"
            } else {
                "Advanced"
            }
            .into(),
            Field::GuidedScope => {
                let scope = self.guided_scope();
                let extra = if self.draft.is_proxy_enabled() {
                    " (+ Proxy)"
                } else {
                    ""
                };
                format!(
                    "{}{extra}  [Space: This computer · Local network · Internet]",
                    scope.label()
                )
            }
            Field::LocalEnabled => onoff(self.draft.is_local_enabled()),
            Field::Lan => onoff(self.draft.lan_addr.is_some()),
            Field::LanDiscovery => onoff(self.draft.lan_discovery),
            Field::AdvertiseName => self
                .draft
                .advertise_name
                .clone()
                .unwrap_or_else(default_friendly_name),
            Field::PairDevice => {
                let active_cnt = self.paired_devices.iter().filter(|d| !d.revoked).count();
                if self.active_pair_invite.is_some() {
                    format!(
                        "Invite open (5m single-use) · {active_cnt} paired  [Enter: New phrase]"
                    )
                } else {
                    format!("[Pair device (7-word SPAKE2+)] · {active_cnt} paired")
                }
            }
            Field::Password => self.password_label(),
            Field::ConnectUrl => {
                if self.connect_url.is_empty() {
                    "Automatic LAN discovery".into()
                } else {
                    self.connect_url.clone()
                }
            }
            Field::ConnectHost => "[Enter phrase from another host]".into(),
            Field::ConnectBrowser => onoff(self.connect_browser),
            Field::ExportLanCa => "[Export certificate and show trust steps]".into(),
            Field::LocalAddr
            | Field::LocalPort
            | Field::ProxyAddr
            | Field::ProxyPort
            | Field::Listen
            | Field::HttpsPort => self.endpoint_value(field),
            Field::ProxyEnabled => onoff(self.draft.is_proxy_enabled()),
            Field::TrustedProxies => self.draft.trusted_proxies.join(", "),
            Field::ProxyProtocol => onoff(self.draft.proxy_protocol),
            Field::ProxyTls => onoff(self.draft.proxy_tls),
            Field::RemoteEnabled => onoff(self.draft.is_remote_enabled()),
            Field::ValidationPort => self
                .draft
                .http_addr
                .parse::<std::net::SocketAddr>()
                .map(|a| a.port().to_string())
                .unwrap_or_default(),
            Field::PublicPort => self
                .draft
                .external_https_port
                .map(|p| p.to_string())
                .unwrap_or_default(),
            Field::CertPath => self.draft.tls_cert.clone().unwrap_or_default(),
            Field::KeyPath => self.draft.tls_key.clone().unwrap_or_default(),
            Field::Certificate if self.draft.tls_cert.is_some() || self.draft.tls_key.is_some() => {
                "Manual PEM (Advanced)".into()
            }
            Field::Certificate => {
                if self.draft.self_signed {
                    "LAN only (HTTPS)".into()
                } else {
                    format!("ACME (also binds HTTP {})", self.draft.http_addr)
                }
            }
            Field::Domains => self.draft.domains.join(", "),
            Field::PublicIp => self.draft.public_ip.clone().unwrap_or_default(),
            Field::AcmeEnv => if self.draft.acme_production {
                "production"
            } else {
                "staging"
            }
            .into(),
            Field::AcmeEmail => self.draft.acme_email.clone().unwrap_or_default(),
            Field::NoIpCert => onoff(!self.draft.no_ip_cert),
            Field::NoHttpRedirect => onoff(!self.draft.no_http_redirect),
            _ => String::new(),
        }
    }

    pub(super) fn tab_bar_text(&self) -> String {
        let g = if self.page == Page::Guided {
            ">[1] Guided<"
        } else {
            " [1] Guided "
        };
        let a = if self.page == Page::Advanced {
            ">[2] Advanced<"
        } else {
            " [2] Advanced "
        };
        let mk = |b: bool| if b { "✓" } else { "·" };
        let summary = format!(
            "Local {} Proxy {} Remote {}",
            mk(self.draft.is_local_enabled()),
            mk(self.draft.is_proxy_enabled()),
            mk(self.draft.is_remote_enabled()),
        );
        let help = if self.help_mode { "[? ON]" } else { "[?]" };
        let m = if self.page == Page::Mcp {
            ">[5] MCP<"
        } else {
            " [5] MCP "
        };
        format!(" {g}  {a}  {m}   {summary}   {help}")
    }

    pub(super) fn action_bar_text(&self) -> String {
        let pending = self.has_pending_changes();
        if self.status.running {
            let apply_lbl = if pending {
                "[a] Apply (restarts)"
            } else {
                "[a] Apply"
            };
            format!(" {apply_lbl}  [o] Open  [p] Pair  [x] Stop sharing  [s] Stop  [r] Refresh  [i] Access")
        } else if pending {
            " [a] Apply  [s] Start  [o] Open  [p] Pair  [d] Discard  [?] Help  [i] Access".into()
        } else {
            " [s] Start  [a] Apply  [o] Open  [p] Pair  [?] Help  [r] Refresh  [i] Access".into()
        }
    }

    fn row_label(&self, field: Field) -> &'static str {
        if self.page == Page::Guided && self.guided_scope() == GuidedScope::LocalNetwork {
            match field {
                Field::LocalAddr => return "LAN IP",
                Field::LocalPort => return "LAN port",
                _ => {}
            }
        }
        field.label()
    }

    pub(super) fn field_capacity(rows: usize) -> usize {
        let bottom_rows = if rows >= 17 {
            6
        } else if rows >= 13 {
            4
        } else {
            1
        };
        rows.saturating_sub(3 + bottom_rows).max(1)
    }

    pub fn render(&mut self, rows: usize, cols: usize) -> RenderedWeb {
        self.last_rows = rows.max(1);
        self.last_cols = cols.max(1);
        if let Some(offset) = self.setup.guide {
            return self.render_guide(rows, cols, offset);
        }
        let w = cols.max(20);
        let pending = self.has_pending_changes();
        let usable = compute_usable_urls(&self.status, &self.saved, &self.setup.addresses);

        let title_right = if let Some(op) = self.in_flight_label() {
            op.to_string()
        } else if self.status.running {
            format!("Running (PID {})", self.status.pid.unwrap_or(0))
        } else if self.setup.failure_diag.is_some() {
            "Failed".into()
        } else {
            "Stopped".into()
        };

        let mut out = RenderedWeb {
            title: "Server — Web & ACME".into(),
            title_right,
            cursor_row: -1,
            cursor_col: -1,
            cursor_visible: false,
            ..Default::default()
        };
        let push = |out: &mut RenderedWeb, row: usize, text: String, role: u8| {
            if row < rows {
                out.spans.push(Span {
                    text,
                    role,
                    row: row as u16,
                });
            }
        };

        // Row 0: Lifecycle state + Active bound listener truth + Pending badge.
        let badge = if pending { "  [Pending changes]" } else { "" };
        let (hdr, hdr_role) = if let Some(op) = self.in_flight_label() {
            (format!(" ◐ {op}{badge}"), ROLE_WARN)
        } else if self.status.running {
            let binds = if usable.active_binds.is_empty() {
                "active".into()
            } else {
                usable.active_binds.join(", ")
            };
            let role = if self.setup.failure_diag.is_some() {
                ROLE_WARN
            } else {
                ROLE_OK
            };
            (format!(" ● Active{badge} · Listening on {binds}"), role)
        } else if self.setup.failure_diag.is_some() {
            (
                format!(
                    " ✕ Failed{badge} · Stopped (Saved: {})",
                    self.saved_target_summary()
                ),
                ROLE_ERR,
            )
        } else {
            (
                format!(" ○ Stopped{badge} · Saved: {}", self.saved_target_summary()),
                ROLE_DIM,
            )
        };
        push(&mut out, 0, clip(&hdr, w), hdr_role);

        // Row 1: Guided / Advanced view switch + listener check summary + [?] Help.
        push(&mut out, 1, clip(&self.tab_bar_text(), w), ROLE_ACCENT);

        // Row 2: Action bar OR Help banner.
        if self.help_mode {
            push(
                &mut out,
                2,
                clip(
                    " Help mode: click or Enter any option for details (? to exit)",
                    w,
                ),
                ROLE_WARN,
            );
        } else {
            push(&mut out, 2, clip(&self.action_bar_text(), w), ROLE_KEY);
        }

        // Rows 3..: Visible fields + Paired devices.
        let items = self.visible_rows();
        let bottom_rows = if rows >= 17 {
            6
        } else if rows >= 13 {
            4
        } else {
            1
        };
        let list_cap = Self::field_capacity(rows);
        if self.sel >= items.len() {
            self.sel = items.len().saturating_sub(1);
        }
        if self.sel < self.scroll {
            self.scroll = self.sel;
        }
        if self.sel >= self.scroll + list_cap {
            self.scroll = self.sel + 1 - list_cap;
        }

        for (r, (idx, &item)) in
            (3..).zip(items.iter().enumerate().skip(self.scroll).take(list_cap))
        {
            let selected = idx == self.sel;
            let prefix = if selected { "▸" } else { " " };
            match item {
                RowItem::RememberedHost(idx) => {
                    if let Some(host) = self.remembered_hosts.get(idx) {
                        let line = format!("{prefix} Reconnect       {}  [Enter]", host.server_url);
                        push(
                            &mut out,
                            r,
                            clip(&line, w),
                            if selected { ROLE_SELECTED } else { ROLE_OK },
                        );
                    }
                }
                RowItem::PairedDevice(d_idx) => {
                    if let Some(dev) = self.paired_devices.get(d_idx) {
                        let route = if dev.route_used == "desktop-helper-loopback" {
                            "desktop-helper"
                        } else {
                            "direct-https"
                        };
                        let line = format!(
                            "{prefix} {:<15} {} ({route})   [Enter: Revoke]",
                            "Paired device", dev.device_name
                        );
                        push(
                            &mut out,
                            r,
                            clip(&line, w),
                            if selected { ROLE_SELECTED } else { ROLE_OK },
                        );
                    }
                }
                RowItem::Field(field) => {
                    let dimmed = self.field_dimmed(field);
                    let mut cursor = 0;
                    let val = if field == Field::ConnectHost && self.editing == Some(field) {
                        let label = "*".repeat(self.edit_buf.chars().count().min(32));
                        cursor = label.len();
                        label
                    } else if field == Field::Password {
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
                        if v.is_empty() {
                            "(unset)".into()
                        } else {
                            v
                        }
                    };
                    let note = if dimmed { "  (off)" } else { "" };
                    let line = format!("{prefix} {:<15} {val}{note}", self.row_label(field));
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
            }
        }

        // Bottom truth pane (rows - bottom_rows .. rows - 1).
        if bottom_rows >= 4 {
            let base = rows - bottom_rows;
            let avail = bottom_rows - 1;
            self.render_bottom_pane(&mut out, base, avail, w, &usable);
        }

        // Final footer row (rows - 1).
        let footer = if self.editing == Some(Field::ConnectHost) {
            self.notice
                .as_deref()
                .unwrap_or(" Enter seven words from host  Enter Connect  Esc Cancel")
        } else if self.editing == Some(Field::Password) {
            self.notice
                .as_deref()
                .unwrap_or(" Minimum 8 characters   Enter Continue   Esc Cancel")
        } else if self.editing.is_some() {
            self.notice
                .as_deref()
                .unwrap_or(" ← → Home/End Move   Paste host:port   Enter Commit   Esc Cancel")
        } else if let Some(msg) = self.notice.as_deref() {
            msg
        } else if self.show_pair_card && self.active_pair_phrase.is_some() {
            " v Show/Hide phrase privately  [ / ] Details  x Stop sharing  Esc Dismiss"
        } else if let Some(d) = self.setup.failure_diag.as_ref().filter(|_| bottom_rows < 4) {
            &d.cause
        } else if self.help_mode {
            " Click or Enter any option for details  ? Exit help  Esc Close"
        } else {
            " 1 Guided  2 Advanced  5 MCP  Enter Edit  a Apply  s Start/Stop  p Pair  q Close"
        };
        if rows > 0 {
            let err_footer = self.notice.as_deref().is_some_and(|s| {
                s.contains("Invalid")
                    || s.contains("fail")
                    || s.contains("already")
                    || s.contains("Set ")
                    || s.contains("differ")
            });
            push(
                &mut out,
                rows - 1,
                clip(footer, w),
                if err_footer { ROLE_ERR } else { ROLE_DIM },
            );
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
                "What it does"
                    | "How the On/Off switch behaves"
                    | "How it behaves"
                    | "Security caveat"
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
