//! Connection guidance, pairing cards, and scrollable service diagnostics.
use super::help_cards::wrap_lines;
use super::render::clip;
use super::{
    Field, GuidedScope, RenderedWeb, Span, WebPanel, ROLE_ACCENT, ROLE_DIM, ROLE_ERR, ROLE_KEY,
    ROLE_NORMAL, ROLE_OK, ROLE_WARN,
};
use crate::web::state::{now_unix, CertSlotStatus};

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

fn cert_summary(slot: &CertSlotStatus) -> Option<String> {
    if !slot.enabled {
        return None;
    }
    let exp = slot
        .remaining_secs
        .map(fmt_remaining)
        .unwrap_or_else(|| "pending".into());
    let ari = slot
        .ari_window_start_unix
        .map(|s| {
            let d = s.saturating_sub(now_unix());
            if d <= 0 {
                " ARI:now".into()
            } else {
                format!(" ARI:{}", fmt_remaining(d as u64))
            }
        })
        .unwrap_or_default();
    Some(format!("exp:{exp}{ari}"))
}

impl WebPanel {
    pub(super) fn saved_target_summary(&self) -> String {
        if self.saved.is_remote_enabled() {
            format!("HTTPS {}", self.saved.https_addr)
        } else if let Some(lan) = self
            .saved
            .lan_addr
            .filter(|_| self.saved.is_local_enabled())
        {
            format!("LAN HTTPS {lan}")
        } else if self.saved.is_local_enabled() {
            format!("HTTP {}", self.saved.http_only_addr)
        } else if self.saved.is_proxy_enabled() {
            format!("Proxy {}", self.saved.proxy_addr)
        } else {
            "disabled".into()
        }
    }

    pub(super) fn draft_target_summary(&self) -> String {
        if self.draft.is_remote_enabled() {
            format!("HTTPS {}", self.draft.https_addr)
        } else if let Some(lan) = self
            .draft
            .lan_addr
            .filter(|_| self.draft.is_local_enabled())
        {
            format!("LAN HTTPS {lan}")
        } else if self.draft.is_local_enabled() {
            format!("HTTP {}", self.draft.http_only_addr)
        } else if self.draft.is_proxy_enabled() {
            format!("Proxy {}", self.draft.proxy_addr)
        } else {
            "disabled".into()
        }
    }

    pub(super) fn wildcard_note(&self) -> Option<String> {
        let ep = if self.draft.is_remote_enabled() {
            self.endpoint(Field::Listen).ok()
        } else if self.draft.is_local_enabled() {
            self.endpoint(Field::LocalAddr).ok()
        } else {
            None
        }?;
        if ep.ip().is_unspecified() {
            let fam = if ep.is_ipv6() { "IPv6" } else { "IPv4" };
            Some(format!(
                "Wildcard {ep} listens on all {fam} interfaces on this host; clients connect via your LAN IP."
            ))
        } else {
            None
        }
    }

    pub(super) fn next_action_hint(&self) -> String {
        if let Some(op) = self.in_flight_label() {
            return format!("Next: {op}");
        }
        if self.has_pending_changes() {
            if self.status.running {
                return "Next: Press a to Apply (restarts active server), or d to Discard.".into();
            }
            return "Next: Press a to Apply configuration, or s to Apply & Start.".into();
        }
        if !self.status.running {
            return match self.guided_scope() {
                GuidedScope::LocalNetwork => {
                    "Next: Press p to Pair a device (7-word phrase), or s to Start.".into()
                }
                _ => "Next: Press s to Start, or o to Start & Open locally.".into(),
            };
        }
        match self.guided_scope() {
            GuidedScope::ThisComputer => {
                "Next: Press o to Open on this computer (direct local session, no token paste)."
                    .into()
            }
            GuidedScope::LocalNetwork => {
                "Next: Press p to Pair a LAN device, or x to Stop sharing.".into()
            }
            GuidedScope::Internet => {
                "Next: Share public HTTPS domain, or press x to Stop sharing.".into()
            }
        }
    }

    pub(super) fn render_bottom_pane(
        &mut self,
        out: &mut RenderedWeb,
        base: usize,
        avail: usize,
        w: usize,
        usable: &crate::web::listeners::UsableUrls,
    ) {
        let mut lines: Vec<(String, u8)> = Vec::new();
        if let Some(ref diag) = self.setup.failure_diag {
            let raw_lines = diag.to_lines();
            let refs: Vec<&str> = raw_lines.iter().map(String::as_str).collect();
            let wrapped = wrap_lines(&refs, w.saturating_sub(3));
            let max_scroll = wrapped.len().saturating_sub(avail.saturating_sub(1).max(1));
            self.diag_scroll = self.diag_scroll.min(max_scroll);
            for l in wrapped
                .iter()
                .skip(self.diag_scroll)
                .take(avail.saturating_sub(1).max(1))
            {
                lines.push((format!("  {l}"), ROLE_ERR));
            }
            lines.push((
                format!(
                    "  [ / ] Scroll diagnostic ({}/{})   [c] Copy scrubbed diagnostic   [a] Retry Apply",
                    self.diag_scroll + 1,
                    max_scroll + 1
                ),
                ROLE_KEY,
            ));
        } else if self.show_trust_card {
            for line in self
                .notice
                .as_deref()
                .unwrap_or("Exporting LAN CA…")
                .lines()
            {
                lines.push((line.to_owned(), ROLE_NORMAL));
            }
        } else if self.show_pair_card && self.active_pair_phrase.is_some() {
            let phrase_disp = if self.hide_pair_phrase || self.recorded_session {
                "••••• ••••• ••••• ••••• ••••• ••••• •••••  ([v] Show)"
            } else {
                self.active_pair_phrase
                    .as_deref()
                    .map(String::as_str)
                    .unwrap_or("")
            };
            let lan_url = usable
                .lan_connect_urls
                .first()
                .cloned()
                .unwrap_or_else(|| self.draft_preview_url());
            for line in wrap_lines(
                &[&format!("7-word phrase: {phrase_disp}")],
                w.saturating_sub(2),
            ) {
                lines.push((format!("  {line}"), ROLE_ACCENT));
            }
            let cmd = if self.draft.lan_discovery {
                format!(
                    "  Desktop Server window: Connect to host (discovery, or Host URL {lan_url})"
                )
            } else {
                format!("  Desktop Server window: Host URL {lan_url}, then Connect to host (discovery off)")
            };
            lines.push((cmd, ROLE_OK));
            lines.push((
                format!("  Browser pair:  {lan_url}/pair   (when LAN CA is trusted)"),
                ROLE_NORMAL,
            ));
            lines.push((
                "  One-time SPAKE2+ invite · never in URLs or logs · [x] Stop sharing".into(),
                ROLE_DIM,
            ));
        } else if self.page == super::Page::Mcp {
            for text in [
                "  Private: outbound only; web sharing may stay stopped.",
                "  ChatGPT: Add custom MCP server > Tunnel",
                "  Select the associated workspace tunnel.",
            ] {
                lines.push((text.into(), ROLE_DIM));
            }
        } else {
            if self.has_pending_changes() {
                lines.push((
                    format!(
                        "  Edited: {}   (Saved: {})",
                        self.draft_target_summary(),
                        self.saved_target_summary()
                    ),
                    ROLE_WARN,
                ));
            }
            if let Some(ref stale) = self.stale_status_note {
                lines.push((format!("  {stale}"), ROLE_WARN));
            }
            if self.status.running {
                if let Some(first_lan) = usable.lan_connect_urls.first() {
                    lines.push((
                        format!("  Connect from another device at {first_lan}"),
                        ROLE_OK,
                    ));
                    if usable.lan_connect_urls.len() > 1 {
                        for url in &usable.lan_connect_urls[1..] {
                            lines.push((format!("  Additional LAN interface: {url}"), ROLE_OK));
                        }
                    }
                } else if let Some(ref loc) = usable.local_connect_url {
                    lines.push((format!("  Connect on this computer at {loc}"), ROLE_OK));
                }
                if let Some(ref pub_url) = usable.forwarded_or_public_url {
                    lines.push((format!("  Public / forwarded URL: {pub_url}"), ROLE_ACCENT));
                }
                if let Some(ref reason) = usable.missing_url_reason {
                    lines.push((format!("  {reason}"), ROLE_WARN));
                }
            } else if let Some(ref open_u) = self.last_open_url {
                lines.push((format!("  Last open URL: {open_u}"), ROLE_ACCENT));
            } else {
                lines.push((
                    format!("  Target address: {}", self.draft_preview_url()),
                    ROLE_NORMAL,
                ));
            }
            if let Some(ref open_u) = self.last_open_url.as_ref().filter(|_| self.status.running) {
                if usable.local_connect_url.as_deref() != Some(open_u.as_str()) {
                    lines.push((format!("  Open URL: {open_u}"), ROLE_ACCENT));
                }
            }
            if let Some(w_note) = self.wildcard_note() {
                lines.push((format!("  {w_note}"), ROLE_DIM));
            }
            lines.push((format!("  {}", self.next_action_hint()), ROLE_ACCENT));
            let tok_path = self.status.operator_token_path.clone().unwrap_or_else(|| {
                self.store_dir
                    .join("web/operator.token")
                    .display()
                    .to_string()
            });
            let cert_extra = cert_summary(&self.status.fqdn_cert)
                .or_else(|| cert_summary(&self.status.ip_cert))
                .map(|c| format!(" · Cert {c}"))
                .unwrap_or_default();
            lines.push((
                clip_tail("  Token file: ", &format!("{tok_path}{cert_extra}"), w),
                ROLE_DIM,
            ));
        }

        if self.setup.failure_diag.is_none() {
            // Connection lists and trust guidance must remain reachable at compact sizes.
            let mut wrapped = Vec::new();
            for (text, role) in lines {
                for line in wrap_lines(&[text.trim()], w.saturating_sub(2)) {
                    let chars: Vec<char> = line.chars().collect();
                    if chars.is_empty() {
                        wrapped.push((String::new(), role));
                    }
                    for chunk in chars.chunks(w.saturating_sub(2).max(1)) {
                        wrapped.push((format!("  {}", chunk.iter().collect::<String>()), role));
                    }
                }
            }
            let scrollable = wrapped.len() > avail;
            let cap = avail.saturating_sub(usize::from(scrollable)).max(1);
            let max_scroll = wrapped.len().saturating_sub(cap);
            self.diag_scroll = self.diag_scroll.min(max_scroll);
            lines = wrapped
                .into_iter()
                .skip(self.diag_scroll)
                .take(cap)
                .collect();
            if scrollable {
                lines.push((
                    format!(
                        "  [ / ] Scroll details ({}/{})",
                        self.diag_scroll + 1,
                        max_scroll + 1
                    ),
                    ROLE_KEY,
                ));
            }
        }

        for (i, (txt, role)) in lines.into_iter().take(avail).enumerate() {
            out.spans.push(Span {
                text: clip(&txt, w),
                role,
                row: (base + i) as u16,
            });
        }
    }
}
