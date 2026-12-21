//! Keyboard and pointer handling for the floating Backmux Web & ACME Server panel.
use super::{Field, WebAction, WebPanel};
use crate::web::state::WebMode;

impl WebPanel {
    pub fn handle_key(&mut self, key: &[u8]) -> WebAction {
        if let Some(field) = self.editing {
            return self.handle_edit_key(field, key);
        }
        match key {
            b"q" | b"\x1b" => {
                self.open = false;
                WebAction::Close
            }
            b"j" | b"\x1b[B" => {
                self.sel = (self.sel + 1).min(Field::ALL.len() - 1);
                WebAction::Redraw
            }
            b"k" | b"\x1b[A" => {
                self.sel = self.sel.saturating_sub(1);
                WebAction::Redraw
            }
            b"s" => self.toggle_service(),
            b"R" => self.restart_service(),
            b"o" => self.open_browser(),
            b"n" => self.renew_certs(),
            b"r" => {
                self.refresh();
                WebAction::Notice("Status refreshed".into())
            }
            b"m" => {
                self.config.mode = self.config.mode.next();
                self.save_config()
            }
            b"a" => {
                self.config.acme_production = !self.config.acme_production;
                self.save_config()
            }
            b"i" => {
                self.config.no_ip_cert = !self.config.no_ip_cert;
                self.save_config()
            }
            b"p" => {
                self.config.proxy_protocol = !self.config.proxy_protocol;
                self.save_config()
            }
            b"h" => {
                self.config.no_http_redirect = !self.config.no_http_redirect;
                self.save_config()
            }
            b"e" | b"\r" | b"\n" => self.activate_selected(),
            _ => WebAction::None,
        }
    }

    fn activate_selected(&mut self) -> WebAction {
        let field = Field::ALL[self.sel];
        match field {
            Field::Mode => {
                self.config.mode = self.config.mode.next();
                self.save_config()
            }
            Field::AcmeEnv => {
                self.config.acme_production = !self.config.acme_production;
                self.save_config()
            }
            Field::NoIpCert => {
                self.config.no_ip_cert = !self.config.no_ip_cert;
                self.save_config()
            }
            Field::ProxyProtocol => {
                self.config.proxy_protocol = !self.config.proxy_protocol;
                self.save_config()
            }
            Field::NoHttpRedirect => {
                self.config.no_http_redirect = !self.config.no_http_redirect;
                self.save_config()
            }
            _ if field.is_text() => {
                self.edit_buf = self.field_value(field);
                self.editing = Some(field);
                WebAction::Redraw
            }
            _ => WebAction::None,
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
                self.editing = None;
                self.edit_buf.clear();
                match field {
                    Field::Listen => match self.config.mode {
                        WebMode::HttpOnly => self.config.http_only_addr = raw,
                        WebMode::Edge | WebMode::ReverseProxy => self.config.https_addr = raw,
                    },
                    Field::Domains => {
                        self.config.domains = raw
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect();
                    }
                    Field::PublicIp => {
                        self.config.public_ip = (!raw.is_empty()).then_some(raw);
                    }
                    Field::AcmeEmail => {
                        self.config.acme_email = (!raw.is_empty()).then_some(raw);
                    }
                    Field::TrustedProxies => {
                        self.config.trusted_proxies = raw
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(String::from)
                            .collect();
                    }
                    _ => {}
                }
                self.save_config()
            }
            b"\x7f" | b"\x08" => {
                self.edit_buf.pop();
                WebAction::Redraw
            }
            bytes => {
                if let Ok(text) = std::str::from_utf8(bytes) {
                    if text.chars().all(|c| !c.is_control()) {
                        self.edit_buf.push_str(text);
                        return WebAction::Redraw;
                    }
                }
                WebAction::None
            }
        }
    }

    pub fn handle_mouse(&mut self, button: i32, row: i32, col: i32, release: bool) -> WebAction {
        if release || (button & 96) != 0 || row < 0 || col < 0 {
            return WebAction::None;
        }
        let r = row as usize;
        if r == 1 {
            // Simple row-1 action bar hit regions.
            if self.status.running {
                if col < 11 {
                    return self.toggle_service();
                } else if col < 24 {
                    return self.restart_service();
                } else if col < 33 {
                    return self.open_browser();
                } else if col < 44 {
                    return self.renew_certs();
                } else {
                    self.refresh();
                    return WebAction::Notice("Status refreshed".into());
                }
            } else if col < 12 {
                return self.toggle_service();
            } else if col < 21 {
                return self.open_browser();
            } else if col < 30 {
                self.config.mode = self.config.mode.next();
                return self.save_config();
            } else if col < 39 {
                self.config.acme_production = !self.config.acme_production;
                return self.save_config();
            } else {
                self.refresh();
                return WebAction::Notice("Status refreshed".into());
            }
        }
        if r >= 2 && r < 2 + Field::ALL.len() {
            self.sel = r - 2;
            return self.activate_selected();
        }
        WebAction::Redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_cleanly_at_80x24_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let web_dir = dir.path().join("web");
        std::fs::create_dir_all(&web_dir).unwrap();
        let secret = "top-secret-operator-value-never-show";
        std::fs::write(web_dir.join("operator.token"), secret).unwrap();

        let mut panel = WebPanel::new(dir.path().to_path_buf(), None);
        panel.show(None);
        let frame = panel.render(18, 74);
        assert!(frame.title.contains("Server"));
        let joined: String = frame.spans.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n");
        assert!(joined.contains("Stopped"));
        assert!(joined.contains("operator.token"));
        assert!(!joined.contains(secret), "secret leaked in rendered frame");

        // Toggle mode via keyboard and verify config persisted.
        let _ = panel.handle_key(b"m");
        assert_eq!(panel.config.mode, WebMode::Edge);
        assert_eq!(crate::web::state::WebConfigFile::load(dir.path()).mode, WebMode::Edge);
    }
}
