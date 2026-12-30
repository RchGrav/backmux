//! Keyboard and pointer handling for the checkable Server panel and `?` help cards.
use super::{Field, Page, WebAction, WebPanel};
use crate::web::state::WebConfigFile;

impl WebPanel {
    fn switch_page(&mut self, page: Page) -> WebAction {
        self.cancel_edit();
        self.notice = None;
        self.page = page;
        self.sel = 0;
        self.scroll = 0;
        self.editing = None;
        WebAction::Redraw
    }

    fn toggle_proxy_enabled(&mut self) -> WebAction {
        if self.config.is_proxy_enabled() {
            self.config.proxy_enabled = Some(false);
            return self.save_config(true);
        }
        let has_ips = self.config.trusted_proxies.iter().any(|s| !s.trim().is_empty());
        if !has_ips {
            let msg = "Set Authorized proxy IPs before enabling Proxy mode.".to_string();
            self.notice = Some(msg.clone());
            return WebAction::Notice(msg);
        }
        if !self.auth_configured {
            return self.begin_password(None);
        }
        self.config.proxy_enabled = Some(true);
        self.save_config(true)
    }

    fn toggle_proxy_protocol(&mut self) -> WebAction {
        if self.config.proxy_protocol {
            self.config.proxy_protocol = false;
            return self.save_config(true);
        }
        let has_ips = self.config.trusted_proxies.iter().any(|s| !s.trim().is_empty());
        if !has_ips {
            let msg = "Set Authorized proxy IPs before enabling PROXY protocol.".to_string();
            self.notice = Some(msg.clone());
            return WebAction::Notice(msg);
        }
        self.config.proxy_protocol = true;
        self.save_config(true)
    }

    fn toggle_current_mode(&mut self) -> WebAction {
        match self.page {
            Page::Local => {
                self.config.local_enabled = Some(!self.config.is_local_enabled());
                self.save_config(true)
            }
            Page::Proxy => self.toggle_proxy_enabled(),
            Page::Remote => {
                if !self.config.is_remote_enabled() && !self.setup.password_set {
                    return self.begin_password(None);
                }
                self.config.remote_enabled = Some(!self.config.is_remote_enabled());
                self.save_config(true)
            }
            Page::Advanced => self.activate_selected(),
        }
    }

    pub fn handle_key(&mut self, key: &[u8]) -> WebAction {
        if self.setup.fd().is_some() && !matches!(key,b"q" | b"\x1b") { return WebAction::None; }
        if self.setup.guide.is_some() { return self.guide_key(key); }
        if self.editing == Some(Field::Password) { return self.password_key(key); }
        if let Some(field) = self.editing {
            return self.handle_edit_key(field, key);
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
            self.open = false;
            return WebAction::Close;
        }
        let fields = self.page.fields();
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
            b"1" => self.switch_page(Page::Local),
            b"2" => self.switch_page(Page::Proxy),
            b"3" => self.switch_page(Page::Remote),
            b"4" => self.switch_page(Page::Advanced),
            b"\t" => self.switch_page(self.page.next()),
            b"j" | b"\x1b[B" => {
                self.sel = (self.sel + 1).min(fields.len().saturating_sub(1));
                WebAction::Redraw
            }
            b"k" | b"\x1b[A" => {
                self.sel = self.sel.saturating_sub(1);
                WebAction::Redraw
            }
            b" " => self.activate_selected(),
            b"s" => self.toggle_service(),
            b"R" => self.restart_service(),
            b"o" => self.open_browser(),
            b"n" => self.renew_certs(),
            b"r" => {
                self.refresh();
                WebAction::Notice("Status refreshed".into())
            }
            b"e" | b"\r" | b"\n" => {
                if self.help_mode {
                    let f = fields.get(self.sel).copied().unwrap_or(Field::Mode);
                    self.active_help = Some(f);
                    WebAction::Redraw
                } else {
                    self.activate_selected()
                }
            }
            _ => WebAction::None,
        }
    }

    fn activate_selected(&mut self) -> WebAction {
        let fields = self.page.fields();
        let Some(&field) = fields.get(self.sel) else {
            return WebAction::None;
        };
        if self.help_mode {
            self.active_help = Some(field);
            return WebAction::Redraw;
        }
        match field {
            Field::Lan => {
                let addr = if self.config.lan_addr.is_some() { "127.0.0.1" } else { "0.0.0.0" };
                self.update_endpoint(Field::Lan, addr)
            }
            Field::Password => self.begin_password(None),
            Field::LocalEnabled => {
                self.config.local_enabled = Some(!self.config.is_local_enabled());
                self.save_config(true)
            }
            Field::ProxyEnabled => self.toggle_proxy_enabled(),
            Field::ProxyProtocol => self.toggle_proxy_protocol(),
            Field::ProxyTls => {
                self.config.proxy_tls = !self.config.proxy_tls;
                self.save_config(true)
            }
            Field::RemoteEnabled => {
                if !self.config.is_remote_enabled() && !self.setup.password_set {
                    return self.begin_password(None);
                }
                self.config.remote_enabled = Some(!self.config.is_remote_enabled());
                self.save_config(true)
            }
            Field::Certificate if self.config.tls_cert.is_some() || self.config.tls_key.is_some() => {
                self.report("Clear both PEM paths in Advanced to change certificate mode.")
            }
            Field::Certificate => {
                self.config.self_signed = !self.config.self_signed;
                self.save_config(false)
            }
            Field::AcmeEnv => {
                self.config.acme_production = !self.config.acme_production;
                self.save_config(false)
            }
            Field::NoIpCert => {
                self.config.no_ip_cert = !self.config.no_ip_cert;
                self.save_config(false)
            }
            Field::NoHttpRedirect => {
                self.config.no_http_redirect = !self.config.no_http_redirect;
                self.save_config(false)
            }
            _ if field.is_text() => {
                self.notice = None;
                self.setup.replace = field.is_endpoint() || matches!(field, Field::PublicPort | Field::ValidationPort);
                self.edit_buf = self.field_value(field);
                self.edit_cursor = self.edit_buf.len();
                self.editing = Some(field);
                WebAction::Redraw
            }
            _ => self.toggle_current_mode(),
        }
    }

    fn handle_edit_key(&mut self, field: Field, key: &[u8]) -> WebAction {
        match key {
            b"\x1b" => {
                self.editing = None;
                self.edit_buf.clear();
                WebAction::Redraw
            }
            b"\r" | b"\n" => {
                let raw = self.edit_buf.trim().to_string();
                if field.is_endpoint() {
                    self.setup.replace = true;
                    return self.update_endpoint(field, &raw);
                }
                self.editing = None;
                self.edit_buf.clear();
                match field {
                    Field::ValidationPort | Field::PublicPort | Field::CertPath | Field::KeyPath => return self.save_access(field, raw),
                    Field::Domains => {
                        self.config.domains = raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
                    }
                    Field::PublicIp => self.config.public_ip = (!raw.is_empty()).then_some(raw),
                    Field::AcmeEmail => self.config.acme_email = (!raw.is_empty()).then_some(raw),
                    Field::TrustedProxies => {
                        self.config.trusted_proxies = raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
                        if self.config.trusted_proxies.is_empty() {
                            self.config.proxy_protocol = false;
                            self.config.proxy_enabled = Some(false);
                        }
                    }
                    _ => {}
                }
                self.save_config(false)
            }
            _ => self.edit_text(key),
        }
    }

    pub fn handle_mouse(&mut self, button: i32, row: i32, col: i32, release: bool) -> WebAction {
        if release || (button & 96) != 0 || row < 0 || col < 0 {
            return WebAction::None;
        }
        if self.setup.fd().is_some() { return WebAction::None; }
        if self.setup.guide.is_some() { return WebAction::None; }
        if self.editing.is_some() { self.cancel_edit(); }
        let r = row as usize;
        if r == 1 {
            let tabs = self.tab_bar_text();
            let c = col as usize;
            if let Some(hpos) = tabs.find("[?").map(|b| tabs[..b].chars().count()) {
                if c >= hpos {
                    self.help_mode = !self.help_mode;
                    if !self.help_mode {
                        self.active_help = None;
                    }
                    return WebAction::Redraw;
                }
            }
            if c < 13 {
                let was = self.page == Page::Local;
                let act = self.switch_page(Page::Local);
                return if was && c <= 4 { self.toggle_current_mode() } else { act };
            } else if c < 25 {
                let was = self.page == Page::Proxy;
                let act = self.switch_page(Page::Proxy);
                return if was && (13..=17).contains(&c) { self.toggle_proxy_enabled() } else { act };
            } else if c < 38 {
                let was = self.page == Page::Remote;
                let act = self.switch_page(Page::Remote);
                return if was && (25..=29).contains(&c) { self.toggle_current_mode() } else { act };
            } else {
                return self.switch_page(Page::Advanced);
            }
        }
        if r == 2 && !self.help_mode {
            let access_col = if self.status.running { 56 } else { 43 };
            if col >= access_col { return self.show_guide(); }
            if self.status.running {
                if col < 11 { return self.toggle_service(); }
                if col < 24 { return self.restart_service(); }
                if col < 33 { return self.open_browser(); }
                if col < 44 { return self.renew_certs(); }
                self.refresh();
                return WebAction::Notice("Status refreshed".into());
            } else {
                if col < 12 { return self.toggle_service(); }
                if col < 21 { return self.open_browser(); }
                if col < 31 {
                    self.help_mode = true;
                    return WebAction::Redraw;
                }
                self.refresh();
                return WebAction::Notice("Status refreshed".into());
            }
        }
        if r >= 3 {
            let idx = self.scroll + (r - 3);
            if idx < self.page.fields().len() {
                self.sel = idx;
                return self.activate_selected();
            }
        }
        let _ = WebConfigFile::default();
        WebAction::Redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkable_pages_prerequisites_and_verbatim_proxy_help_card() {
        let dir = tempfile::tempdir().unwrap();
        let web_dir = dir.path().join("web");
        std::fs::create_dir_all(&web_dir).unwrap();
        let secret = "top-secret-operator-value-never-show";
        std::fs::write(web_dir.join("operator.token"), secret).unwrap();

        let mut panel = WebPanel::new(dir.path().to_path_buf(), None);
        panel.show(None);
        let frame = panel.render(18, 74);
        assert!(frame.title.contains("Server — Web & ACME"));
        let joined: String = frame.spans.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(joined.contains("Stopped") && joined.contains("operator.token"));
        assert!(!joined.contains(secret), "secret leaked in rendered frame");

        // Proxy prerequisite blocks enabling without authorized proxy IPs.
        let _ = panel.handle_key(b"2");
        assert_eq!(panel.page, Page::Proxy);
        let act = panel.handle_key(b" ");
        assert!(matches!(act, WebAction::Notice(m) if m.contains("Authorized proxy IPs")));
        assert!(!panel.config.is_proxy_enabled());

        // Help mode opens verbatim PROXY protocol card.
        let _ = panel.handle_key(b"?");
        let help_frame = panel.render(18, 74);
        assert!(help_frame.spans.iter().any(|s| s.text.contains("Help mode: click any option")));
        panel.sel = panel.page.fields().iter().position(|f| *f == Field::ProxyProtocol).unwrap();
        let _ = panel.handle_key(b"\r");
        let card = panel.render_help_card(32, 78).unwrap();
        assert_eq!(card.title, "PROXY protocol");
        let ctxt: String = card.spans.iter().map(|s| s.text.trim()).collect::<Vec<_>>().join(" ");
        assert!(ctxt.contains("HAProxy or NGINX"));
        assert!(ctxt.contains("Security caveat"));
        assert!(ctxt.contains("forged PROXY header"));
    }
}
