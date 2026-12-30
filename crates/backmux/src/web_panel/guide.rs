//! Operator-side access checklist. The browser gets a public route, never a bootstrap secret.
use super::{
    setup::Completion, Field, RenderedWeb, Span, WebAction, WebPanel, ROLE_ACCENT, ROLE_KEY,
    ROLE_NORMAL,
};
use crate::web::{state::CertSlotStatus, windows};
use std::net::SocketAddr;

fn timestamp(t: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(t)
        .map(|t| format!("{} {:02}:{:02} UTC", t.date(), t.hour(), t.minute()))
        .unwrap_or_default()
}

fn describe(lines: &mut Vec<String>, label: &str, s: &CertSlotStatus) {
    if !s.enabled {
        return;
    }
    if let Some(exp) = s.not_after_unix {
        lines.push(format!(
            "{label} • {} • expires {}",
            s.subjects.join(", "),
            timestamp(exp)
        ));
    } else {
        lines.push(format!("{label} • no certificate installed"))
    }
    lines.push(format!(
        "Last result • {}",
        s.last_result.as_deref().unwrap_or("waiting for validation")
    ));
    if let Some(err) = s
        .last_error
        .as_ref()
        .filter(|e| Some(*e) != s.last_result.as_ref())
    {
        lines.push(format!("Last error • {err}"));
    }
    if let Some(next) = s.next_check_unix {
        lines.push(format!("Next renewal check • {}", timestamp(next)))
    }
    if let Some(at) = s.ari_window_start_unix {
        lines.push(format!("CA renewal window opens {}", timestamp(at)))
    }
}

impl WebPanel {
    fn run_access_job(
        &mut self,
        message: &'static str,
        work: impl FnOnce() -> Result<Completion, String> + Send + 'static,
    ) -> WebAction {
        let store = self.store_dir.clone();
        self.run_completion_job(message, message, move || {
            work().map_err(|e| {
                Box::new(crate::web::diag::WebFailureDiag::classify(
                    "Windows sharing",
                    "",
                    &e,
                    None,
                    &store,
                    None,
                ))
            })
        })
    }
    pub(super) fn save_access(&mut self, f: Field, value: String) -> WebAction {
        match f {
            Field::PublicPort if value.is_empty() => self.draft.external_https_port = None,
            Field::PublicPort | Field::ValidationPort => {
                let Ok(port @ 1..=65535) = value.parse::<u16>() else {
                    return self.report("Use a TCP port from 1 to 65535.");
                };
                if f == Field::PublicPort {
                    if port == 80 {
                        return self.report("Public TCP 80 is reserved for HTTP-01.");
                    }
                    self.draft.external_https_port = Some(port);
                } else {
                    let Ok(mut addr) = self.draft.http_addr.parse::<SocketAddr>() else {
                        return self.report("Invalid HTTP-01 address.");
                    };
                    addr.set_port(port);
                    self.draft.http_addr = addr.to_string();
                }
            }
            Field::CertPath => self.draft.tls_cert = (!value.is_empty()).then_some(value),
            Field::KeyPath => self.draft.tls_key = (!value.is_empty()).then_some(value),
            _ => return WebAction::None,
        }
        self.cancel_edit();
        self.mark_draft_edited();
        WebAction::Redraw
    }
    pub(super) fn show_guide(&mut self) -> WebAction {
        self.setup.guide = Some(0);
        self.setup.preview = None;
        self.notice = None;
        self.active_help = None;
        self.help_mode = false;
        WebAction::Redraw
    }
    pub(super) fn guide_key(&mut self, key: &[u8]) -> WebAction {
        let store = self.store_dir.clone();
        let offset = self.setup.guide.unwrap_or(0);
        match key {
            b"q" | b"\x1b" | b"i" => {
                self.setup.guide = None;
                self.setup.preview = None;
            }
            b"j" | b"\x1b[B" => self.setup.guide = Some(offset + 1),
            b"k" | b"\x1b[A" => self.setup.guide = Some(offset.saturating_sub(1)),
            b"r" => {
                self.refresh();
                self.setup.preview = None;
                self.notice = None;
            }
            b"w" => {
                self.setup.guide = Some(0);
                self.setup.preview = None;
                return self.run_access_job("Checking WSL and Windows firewall…", move || {
                    windows::preview(&store).map(Completion::Preview)
                });
            }
            b"\r" | b"\n" if self.setup.preview.is_some() => {
                let plan = self.setup.preview.take().unwrap();
                let project = self.project_root.clone();
                return self.run_access_job("Approve the Windows prompt to share…", move || {
                    windows::enable(&store, project.as_deref(), plan)?;
                    Ok(
                        "Windows sharing configured. Verify HTTPS and WSS from another device."
                            .into(),
                    )
                });
            }
            b"x" => {
                self.setup.preview = None;
                self.setup.guide = Some(0);
                return self.run_access_job("Removing Backmux sharing…", move || {
                    windows::disable(&store)?;
                    Ok("Windows sharing removed.".into())
                });
            }
            _ => return WebAction::None,
        }
        WebAction::Redraw
    }
    fn guide_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if let Some(m) = self
            .setup
            .failure_diag
            .as_ref()
            .map(|d| &d.cause)
            .or(self.notice.as_ref())
        {
            lines.push(m.clone())
        }
        if let Some(plan) = &self.setup.preview {
            lines.push(plan.description());
            lines.push("Enter • apply with Windows approval. NAT restarts the service for the LAN certificate. Esc • cancel.".into());
        }
        if let Some(active) = windows::saved(&self.store_dir) {
            lines.push(format!(
                "Saved • {}  [x] Remove sharing",
                active.description()
            ));
        }
        lines.push(
            "[w] Windows / WSL • preview Private LAN sharing for a running LAN HTTPS listener."
                .into(),
        );
        let c = &self.draft;
        let st = &self.status;
        let port = c
            .external_https_port
            .or_else(|| c.https_addr.parse::<SocketAddr>().ok().map(|a| a.port()))
            .unwrap_or_default();
        lines.push("1  Internet • Guided Internet > Domains or Public IP. Use a full DNS name pointing here or enable IP Cert for a public address.".into());
        let host = c
            .domains
            .first()
            .cloned()
            .or_else(|| {
                c.public_ip.as_ref().map(|s| {
                    if s.contains(':') {
                        format!("[{s}]")
                    } else {
                        s.clone()
                    }
                })
            })
            .unwrap_or_else(|| "<host>".into());
        let url = if port == 443 {
            format!("https://{host}")
        } else {
            format!("https://{host}:{port}")
        };
        if c.tls_cert.is_some() || c.tls_key.is_some() {
            lines.push(
                "Manual PEM • renew both files yourself and restart. No HTTP-01 listener.".into(),
            )
        } else if c.self_signed {
            lines.push(
                "LAN certificate • switch Guided Internet > Certificate to ACME for Internet access.".into(),
            )
        } else {
            lines.push(format!("2  HTTP-01 • public TCP 80 → {}. Keep open for renewal. From outside, check http://{host}/.well-known/backmux-http01 for “Backmux HTTP-01”.",c.http_addr));
            lines.push(
                if c.acme_directory.is_some() {
                    "Custom CA • check browser trust."
                } else if c.acme_production {
                    "Production • verify browser trust after issuance."
                } else {
                    "Staging • test only. Switch ACME to production for browser trust."
                }
                .into(),
            );
            lines.push("Short-lived IP certificates renew automatically. Keep the server running. Use n for manual renewal.".into());
        }
        lines.push(format!("3  Service • public TCP {port} → {}. Start with s or restart with R. Test {url} from another network.",c.https_addr));
        if st.running {
            lines.push(format!(
                "Live • HTTPS {} • HTTP-01 {}",
                st.https_addr.as_deref().unwrap_or("off"),
                if st.https_addr.is_some() && !st.uses_lan_ca {
                    st.http_addr.as_deref().unwrap_or("off")
                } else {
                    "off"
                }
            ));
            if let Some(live) = &st.public_url {
                lines.push(format!("Live URL • {live}"))
            }
            if !st.uses_lan_ca {
                describe(&mut lines, "DNS", &st.fqdn_cert);
                describe(&mut lines, "IP", &st.ip_cert);
            }
        }
        lines.push(format!(
            "4  Desktop sign-in • register {url}/api/auth/oauth/callback with your provider."
        ));
        if self.setup.oidc {
            lines.push(format!("Open {url}/api/auth/oauth/start on the destination desktop or choose Continue with SSO."))
        } else {
            lines.push("Configure SSO with backmux web oauth set --issuer URL --client-id ID --allow-sub SUBJECT. Restart and select Continue with SSO on the desktop.".into());
        }
        lines
    }
    pub(super) fn render_guide(&mut self, rows: usize, cols: usize, offset: usize) -> RenderedWeb {
        let w = cols.saturating_sub(2).max(1);
        let mut lines = Vec::new();
        for s in self.guide_lines() {
            let clean: String = s
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            for line in super::help_cards::wrap_lines(&[&clean], w) {
                lines.extend(
                    line.chars()
                        .collect::<Vec<_>>()
                        .chunks(w)
                        .map(|c| c.iter().collect::<String>()),
                );
            }
        }
        let cap = rows.saturating_sub(1);
        let start = offset.min(lines.len().saturating_sub(cap));
        self.setup.guide = Some(start);
        let mut out = RenderedWeb {
            title: "Server — Access".into(),
            cursor_row: -1,
            cursor_col: -1,
            ..Default::default()
        };
        for (row, text) in lines.iter().skip(start).take(cap).enumerate() {
            out.spans.push(Span {
                row: row as u16,
                text: format!(" {text}"),
                role: if row == 0 { ROLE_ACCENT } else { ROLE_NORMAL },
            })
        }
        if rows > 0 {
            out.spans.push(Span {
                row: cap as u16,
                text: format!(
                    " Esc Back   ↑↓ Scroll   r Refresh   {}/{}",
                    (start + cap).min(lines.len()),
                    lines.len()
                )
                .chars()
                .take(cols)
                .collect(),
                role: ROLE_KEY,
            })
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_mappings_and_live_result_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = WebPanel::new(dir.path().into(), None);
        p.draft.domains = vec!["gui.example.org".into()];
        p.draft.https_addr = "0.0.0.0:8443".into();
        p.save_access(Field::ValidationPort, "8080".into());
        p.save_access(Field::PublicPort, "9443".into());
        p.handle_key(b"a");
        p.refresh();
        p.status.running = true;
        p.status.fqdn_cert = CertSlotStatus {
            enabled: true,
            subjects: vec!["old.example.org".into()],
            not_after_unix: Some(2_000_000_000),
            next_check_unix: Some(1_999_000_000),
            last_result: Some("HTTP-01 refused".into()),
            ..Default::default()
        };
        p.setup.oidc = true;
        p.handle_key(b"i");
        let text = p.guide_lines().join("\n");
        for part in [
            "public TCP 80 → 0.0.0.0:8080",
            "public TCP 9443 → 0.0.0.0:8443",
            "Staging",
            "old.example.org • expires",
            "Next renewal check",
            "HTTP-01 refused",
            "https://gui.example.org:9443/api/auth/oauth/start",
            "/api/auth/oauth/callback",
        ] {
            assert!(text.contains(part), "{part} missing in {text}")
        }
        assert!(!text.contains("#login"));
        p.handle_key(b"j");
        assert_eq!(p.setup.guide, Some(1));
        p.handle_key(b"\x1b");
        assert!(p.setup.guide.is_none());
    }
}
