//! Keyboard and pointer handling for the Guided & Advanced Server window (`A1`–`A3`).
use super::edit::PASTE_START;
use super::{Field, Page, RowItem, WebAction, WebPanel};

impl WebPanel {
    fn switch_page(&mut self, page: Page) -> WebAction {
        self.cancel_edit();
        self.notice = None;
        self.page = page;
        self.sel = 0;
        self.scroll = 0;
        self.diag_scroll = 0;
        WebAction::Redraw
    }

    fn toggle_proxy_enabled(&mut self) -> WebAction {
        if self.draft.is_proxy_enabled() {
            self.draft.proxy_enabled = Some(false);
            self.mark_draft_edited();
            return WebAction::Redraw;
        }
        let has_ips = self
            .draft
            .trusted_proxies
            .iter()
            .any(|s| !s.trim().is_empty());
        if !has_ips {
            return self.report("Set Authorized proxy IPs before enabling Proxy mode.");
        }
        self.draft.proxy_enabled = Some(true);
        self.mark_draft_edited();
        if !self.auth_configured {
            return self.begin_password(None);
        }
        WebAction::Redraw
    }

    fn toggle_proxy_protocol(&mut self) -> WebAction {
        if self.draft.proxy_protocol {
            self.draft.proxy_protocol = false;
            self.mark_draft_edited();
            return WebAction::Redraw;
        }
        let has_ips = self
            .draft
            .trusted_proxies
            .iter()
            .any(|s| !s.trim().is_empty());
        if !has_ips {
            return self.report("Set Authorized proxy IPs before enabling PROXY protocol.");
        }
        self.draft.proxy_protocol = true;
        self.mark_draft_edited();
        WebAction::Redraw
    }

    pub fn handle_key(&mut self, key: &[u8]) -> WebAction {
        if self.in_flight_label().is_some() && !matches!(key, b"q" | b"\x1b") {
            return WebAction::None;
        }
        if self.setup.guide.is_some() {
            return self.guide_key(key);
        }
        if self.editing == Some(Field::ConnectHost) {
            return self.pair_phrase_key(key);
        }
        if self.editing == Some(Field::Password) {
            return self.password_key(key);
        }
        if let Some(field) = self.editing {
            return self.handle_edit_key(field, key);
        }
        // Support direct bracketed paste onto a highlighted text/endpoint row!
        if key.starts_with(PASTE_START) {
            let rows = self.visible_rows();
            if let Some(RowItem::Field(field)) = rows.get(self.sel).copied() {
                if field.is_text() {
                    self.setup.replace = true;
                    self.edit_buf = if field == Field::ConnectUrl {
                        self.connect_url.clone()
                    } else {
                        self.field_value(field)
                    };
                    self.edit_cursor = self.edit_buf.len();
                    self.editing = Some(field);
                    return self.edit_text(key);
                }
            }
        }
        if key == b"\x1b" {
            if self.active_help.is_some() {
                self.active_help = None;
                return WebAction::Redraw;
            }
            if self.help_mode {
                self.help_mode = false;
                return WebAction::Redraw;
            }
            if self.show_trust_card {
                self.show_trust_card = false;
                return WebAction::Redraw;
            }
            if self.show_pair_card {
                self.show_pair_card = false;
                return WebAction::Redraw;
            }
            self.open = false;
            return WebAction::Close;
        }
        let rows = self.visible_rows();
        match key {
            b"q" => {
                self.open = false;
                self.active_help = None;
                self.help_mode = false;
                WebAction::Close
            }
            b"?" => {
                self.help_mode = !self.help_mode;
                if !self.help_mode {
                    self.active_help = None;
                }
                WebAction::Redraw
            }
            b"i" => self.show_guide(),
            b"1" => self.switch_page(Page::Guided),
            b"2" => self.switch_page(Page::Advanced),
            b"5" => self.switch_page(Page::Mcp),
            b"\t" => self.switch_page(self.page.next()),
            b"j" | b"\x1b[B" => {
                self.sel = (self.sel + 1).min(rows.len().saturating_sub(1));
                WebAction::Redraw
            }
            b"k" | b"\x1b[A" => {
                self.sel = self.sel.saturating_sub(1);
                WebAction::Redraw
            }
            b"[" | b"\x1b[5~" => {
                self.diag_scroll = self.diag_scroll.saturating_sub(1);
                WebAction::Redraw
            }
            b"]" | b"\x1b[6~" => {
                self.diag_scroll = self.diag_scroll.saturating_add(1);
                WebAction::Redraw
            }
            b"c" => self.copy_diagnostic(),
            b"v" => {
                if self.active_pair_phrase.is_some() {
                    if self.recorded_session {
                        self.hide_pair_phrase = true;
                        return self.report("Phrase hidden in recorded pane. Use a top-level Server client to view it.");
                    }
                    self.hide_pair_phrase = !self.hide_pair_phrase;
                    self.show_pair_card = true;
                    return WebAction::Redraw;
                }
                WebAction::None
            }
            b"a" | b"R" => self.apply_changes(false),
            b"d" if self.has_pending_changes() => self.discard_draft(),
            b"p" => self.start_pairing(),
            b"x" => self.stop_sharing(),
            b"s" => self.toggle_service(),
            b"o" => self.open_browser(),
            b"n" => self.renew_certs(),
            b"r" => {
                self.refresh();
                WebAction::Notice("Status refreshed".into())
            }
            b" " | b"e" | b"\r" | b"\n" => self.activate_selected(),
            _ => WebAction::None,
        }
    }

    pub(super) fn activate_selected(&mut self) -> WebAction {
        let rows = self.visible_rows();
        let Some(&item) = rows.get(self.sel) else {
            return WebAction::None;
        };
        match item {
            RowItem::RememberedHost(idx) => {
                if self.help_mode {
                    self.active_help = Some(Field::ConnectHost);
                    WebAction::Redraw
                } else {
                    self.reconnect_host(idx)
                }
            }
            RowItem::PairedDevice(idx) => {
                if self.help_mode {
                    self.active_help = Some(Field::PairDevice);
                    return WebAction::Redraw;
                }
                self.revoke_device_at(idx)
            }
            RowItem::Field(field) => {
                if self.help_mode {
                    self.active_help = Some(field);
                    return WebAction::Redraw;
                }
                if super::mcp::FIELDS.contains(&field) {
                    return self.activate_mcp(field);
                }
                match field {
                    Field::GuidedScope => self.set_guided_scope(self.guided_scope().next()),
                    Field::PairDevice => self.start_pairing(),
                    Field::ConnectHost => self.begin_remote_pair(),
                    Field::ExportLanCa => self.export_lan_ca(),
                    Field::ConnectBrowser => {
                        self.connect_browser = !self.connect_browser;
                        WebAction::Redraw
                    }
                    Field::LanDiscovery => {
                        self.draft.lan_discovery = !self.draft.lan_discovery;
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    Field::Lan => {
                        let addr = if self.draft.lan_addr.is_some() {
                            "127.0.0.1"
                        } else {
                            "0.0.0.0"
                        };
                        self.update_endpoint(Field::Lan, addr)
                    }
                    Field::Password => self.begin_password(None),
                    Field::LocalEnabled => {
                        self.draft.local_enabled = Some(!self.draft.is_local_enabled());
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    Field::ProxyEnabled => self.toggle_proxy_enabled(),
                    Field::ProxyProtocol => self.toggle_proxy_protocol(),
                    Field::ProxyTls => {
                        self.draft.proxy_tls = !self.draft.proxy_tls;
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    Field::RemoteEnabled => {
                        if !self.draft.is_remote_enabled() && self.draft.lan_addr.is_some() {
                            self.draft.lan_addr = None;
                        }
                        self.draft.remote_enabled = Some(!self.draft.is_remote_enabled());
                        self.mark_draft_edited();
                        if self.draft.is_remote_enabled() && !self.auth_configured {
                            return self.begin_password(None);
                        }
                        WebAction::Redraw
                    }
                    Field::Certificate
                        if self.draft.tls_cert.is_some() || self.draft.tls_key.is_some() =>
                    {
                        self.report("Clear both PEM paths in Advanced to change certificate mode.")
                    }
                    Field::Certificate => {
                        self.draft.self_signed = !self.draft.self_signed;
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    Field::AcmeEnv => {
                        self.draft.acme_production = !self.draft.acme_production;
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    Field::NoIpCert => {
                        self.draft.no_ip_cert = !self.draft.no_ip_cert;
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    Field::NoHttpRedirect => {
                        self.draft.no_http_redirect = !self.draft.no_http_redirect;
                        self.mark_draft_edited();
                        WebAction::Redraw
                    }
                    _ if field.is_text() => {
                        self.notice = None;
                        self.setup.replace = field.is_endpoint()
                            || matches!(field, Field::PublicPort | Field::ValidationPort);
                        self.edit_buf = if field == Field::ConnectUrl {
                            self.connect_url.clone()
                        } else {
                            self.field_value(field)
                        };
                        self.edit_cursor = self.edit_buf.len();
                        self.editing = Some(field);
                        WebAction::Redraw
                    }
                    _ => WebAction::None,
                }
            }
        }
    }

    fn handle_edit_key(&mut self, field: Field, key: &[u8]) -> WebAction {
        if super::mcp::FIELDS.contains(&field) {
            return self.mcp_edit_key(field, key);
        }
        if !self.in_bracketed_paste && key == b"\x1b" {
            self.cancel_edit();
            self.notice = None;
            return WebAction::Redraw;
        }
        if !self.in_bracketed_paste && matches!(key, b"\r" | b"\n") {
            let raw = self.edit_buf.trim().to_string();
            if field.is_endpoint() {
                return self.update_endpoint(field, &raw);
            }
            match field {
                Field::ValidationPort | Field::PublicPort | Field::CertPath | Field::KeyPath => {
                    return self.save_access(field, raw)
                }
                Field::ConnectUrl => return self.set_connect_url(&raw),
                Field::AdvertiseName => {
                    self.draft.advertise_name = (!raw.is_empty()).then_some(raw);
                }
                Field::Domains => {
                    self.draft.domains = raw
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .collect();
                }
                Field::PublicIp => {
                    if !raw.is_empty() && raw.parse::<std::net::IpAddr>().is_err() {
                        self.setup.replace = false;
                        return self.report("Invalid Public IP. Enter an IPv4 or IPv6 address.");
                    }
                    self.draft.public_ip = (!raw.is_empty()).then_some(raw);
                }
                Field::AcmeEmail => {
                    self.draft.acme_email = (!raw.is_empty()).then_some(raw);
                }
                Field::TrustedProxies => {
                    let mut parsed = Vec::new();
                    for item in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if item.parse::<std::net::IpAddr>().is_err() {
                            self.setup.replace = false;
                            return self.report(format!("Invalid authorized proxy IP '{item}'."));
                        }
                        parsed.push(item.to_string());
                    }
                    self.draft.trusted_proxies = parsed;
                    if self.draft.trusted_proxies.is_empty() {
                        self.draft.proxy_protocol = false;
                        self.draft.proxy_enabled = Some(false);
                    }
                }
                _ => {}
            }
            self.cancel_edit();
            self.mark_draft_edited();
            return WebAction::Redraw;
        }
        self.edit_text(key)
    }

    pub fn handle_mouse(&mut self, button: i32, row: i32, col: i32, release: bool) -> WebAction {
        if release || (button & 96) != 0 || row < 0 || col < 0 {
            return WebAction::None;
        }
        if self.setup.guide.is_some() {
            return WebAction::None;
        }
        if self.in_flight_label().is_some() {
            return WebAction::None;
        }
        if self.editing.is_some() {
            self.cancel_edit();
        }
        let r = row as usize;
        let c = col as usize;
        if r == 1 {
            let tabs = self.tab_bar_text();
            if let Some(hpos) = tabs.find("[?").map(|b| tabs[..b].chars().count()) {
                if c >= hpos {
                    self.help_mode = !self.help_mode;
                    if !self.help_mode {
                        self.active_help = None;
                    }
                    return WebAction::Redraw;
                }
            }
            if c < 15 {
                return self.switch_page(Page::Guided);
            } else if c < 31 {
                return self.switch_page(Page::Advanced);
            } else if c < 41 {
                return self.switch_page(Page::Mcp);
            }
            return WebAction::Redraw;
        }
        if r == 2 && !self.help_mode {
            let bar = self.action_bar_text();
            if let Some(act) = self.click_action_bar(&bar, c) {
                return act;
            }
        }
        if r >= 3 && r < 3 + Self::field_capacity(self.last_rows) {
            let rows = self.visible_rows();
            let idx = self.scroll + (r - 3);
            if idx < rows.len() {
                self.sel = idx;
                return self.activate_selected();
            }
        }
        WebAction::Redraw
    }

    fn click_action_bar(&mut self, bar: &str, col: usize) -> Option<WebAction> {
        for (tag, key) in [
            ("[a]", b"a" as &[u8]),
            ("[s]", b"s"),
            ("[o]", b"o"),
            ("[p]", b"p"),
            ("[x]", b"x"),
            ("[d]", b"d"),
            ("[n]", b"n"),
            ("[r]", b"r"),
            ("[i]", b"i"),
            ("[?]", b"?"),
        ] {
            if let Some(bpos) = bar.find(tag) {
                let start = bar[..bpos].chars().count();
                let seg_end = bar[bpos..]
                    .find("  ")
                    .map(|rel| start + bar[bpos..bpos + rel].chars().count())
                    .unwrap_or_else(|| bar.chars().count());
                if (start..=seg_end).contains(&col) {
                    return Some(self.handle_key(key));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guided_advanced_tabs_prerequisites_bracketed_paste_and_verbatim_proxy_help_card() {
        let dir = tempfile::tempdir().unwrap();
        let web_dir = dir.path().join("web");
        std::fs::create_dir_all(&web_dir).unwrap();
        let secret = "top-secret-operator-value-never-show";
        std::fs::write(web_dir.join("operator.token"), secret).unwrap();

        let mut panel = WebPanel::new(dir.path().to_path_buf(), None);
        panel.show(None);
        let frame = panel.render(19, 76);
        assert!(frame.title.contains("Server — Web & ACME"));
        let joined: String = frame
            .spans
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("Stopped") && joined.contains("Guided") && joined.contains("Advanced")
        );
        assert!(!joined.contains(secret), "secret leaked in rendered frame");

        // Test bracketed paste of wildcard endpoint directly into Local IP.
        panel.sel = 1; // Field::LocalAddr in Guided
        panel.handle_key(b"\r");
        panel.handle_key(b"\x1b[200~0.0.0.0:9443\x1b[201~");
        panel.handle_key(b"\r");
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "0.0.0.0");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "9443");
        assert_eq!(panel.guided_scope().label(), "Local network");

        // Switch to Advanced (key '2'): custom 0.0.0.0:9443 is preserved, Proxy prerequisite enforced.
        panel.handle_key(b"2");
        assert_eq!(panel.page, Page::Advanced);
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "0.0.0.0");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "9443");
        panel.sel = panel
            .visible_rows()
            .iter()
            .position(|r| *r == RowItem::Field(Field::ProxyEnabled))
            .unwrap();
        let act = panel.handle_key(b" ");
        assert!(matches!(act, WebAction::Notice(m) if m.contains("Authorized proxy IPs")));
        assert!(!panel.draft.is_proxy_enabled());

        // Help mode opens verbatim PROXY protocol card.
        panel.handle_key(b"?");
        let help_frame = panel.render(19, 76);
        assert!(help_frame
            .spans
            .iter()
            .any(|s| s.text.contains("Help mode")));
        panel.sel = panel
            .visible_rows()
            .iter()
            .position(|r| *r == RowItem::Field(Field::ProxyProtocol))
            .unwrap();
        panel.handle_key(b"\r");
        let card = panel.render_help_card(32, 78).unwrap();
        assert_eq!(card.title, "PROXY protocol");
        let ctxt: String = card
            .spans
            .iter()
            .map(|s| s.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(ctxt.contains("HAProxy or NGINX"));
        assert!(ctxt.contains("Security caveat"));
        assert!(ctxt.contains("forged PROXY header"));
    }
}
