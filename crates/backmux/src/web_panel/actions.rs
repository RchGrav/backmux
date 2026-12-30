//! Panel actions (`Apply`, `Discard`, `Stop sharing`, `Pair device`, `Revoke`,
//! `Copy diagnostic`, `Open`, and `Renew`) for the unified Server window (`A1`–`A3`).
use super::{setup, Field, WebAction, WebPanel};
use crate::web::diag::{scrub_secrets, WebFailureDiag};
use crate::web::manage;
use crate::web::pairing::{clear_invite, mint_pairing_invite, revoke_paired_device};
use base64::Engine;
use std::io::Write;

impl WebPanel {
    pub(super) fn mark_draft_edited(&mut self) {
        self.draft.sync_legacy_mode();
        self.dirty_draft = self.draft != self.saved;
        self.setup.failure_diag = None;
    }

    pub(super) fn discard_draft(&mut self) -> WebAction {
        self.cancel_edit();
        self.draft = self.saved.clone();
        self.dirty_draft = false;
        self.setup.failure_diag = None;
        self.report("Discarded unapplied changes.")
    }

    pub(super) fn apply_changes(&mut self, start_when_stopped: bool) -> WebAction {
        self.draft.sync_legacy_mode();
        if !self.status.running && !start_when_stopped {
            if let Err(e) = self.draft.validate() {
                let diag = WebFailureDiag::classify(
                    "Apply",
                    "",
                    &e,
                    Some(&self.status),
                    &self.store_dir,
                    self.active_pair_phrase.as_deref().map(String::as_str),
                );
                self.setup.failure_diag = Some(diag);
                self.diag_scroll = 0;
                return self.report(e);
            }
            if let Err(e) = self.draft.save(&self.store_dir) {
                return self.report(e);
            }
            self.saved = self.draft.clone();
            self.dirty_draft = false;
            self.setup.failure_diag = None;
            return self.report("Applied configuration. Press s to start.");
        }
        let op = if self.status.running {
            setup::Service::ApplyRestart
        } else {
            setup::Service::Start
        };
        self.request_service(op)
    }

    pub(super) fn stop_sharing(&mut self) -> WebAction {
        if self.active_pair_invite.is_some() {
            clear_invite(&self.store_dir);
            self.active_pair_invite = None;
            self.active_pair_phrase = None;
            self.show_pair_card = false;
        }
        if self.status.running {
            return self.request_service(setup::Service::Stop);
        }
        if self.draft.lan_addr.is_some() || self.draft.is_remote_enabled() {
            let port = self
                .endpoint(Field::LocalPort)
                .map(|a| a.port())
                .unwrap_or(8787);
            self.draft.lan_addr = None;
            self.draft.http_only_addr = format!("127.0.0.1:{port}");
            self.draft.remote_enabled = Some(false);
            self.draft.local_enabled = Some(true);
            self.mark_draft_edited();
            return self.apply_changes(false);
        }
        self.report("Sharing is already stopped.")
    }

    pub(super) fn start_pairing(&mut self) -> WebAction {
        let port = self
            .endpoint(Field::LocalPort)
            .map(|a| a.port())
            .unwrap_or(8787);
        self.draft.local_enabled = Some(true);
        self.draft.remote_enabled = Some(false);
        if self.draft.lan_addr.is_none() {
            self.draft.lan_addr = Some(format!("0.0.0.0:{port}").parse().unwrap());
        }
        self.mark_draft_edited();
        match mint_pairing_invite(&self.store_dir) {
            Ok((inv, phrase)) => {
                self.lan_pairing_enabled = true;
                self.active_pair_invite = Some(inv);
                self.active_pair_phrase = Some(phrase);
                self.hide_pair_phrase = true;
                self.show_pair_card = true;
                self.setup.failure_diag = None;
                let needs_server =
                    !self.status.running || !self.status.tls || self.has_pending_changes();
                if needs_server {
                    let op = if self.status.running {
                        setup::Service::ApplyRestart
                    } else {
                        setup::Service::Start
                    };
                    return self.request_service(op);
                }
                self.report("7-word pairing phrase ready.")
            }
            Err(e) => self.report(e),
        }
    }

    pub(super) fn revoke_device_at(&mut self, idx: usize) -> WebAction {
        let Some(dev) = self.paired_devices.get(idx).cloned() else {
            return WebAction::None;
        };
        match revoke_paired_device(&self.store_dir, None, &dev.device_id) {
            Ok(true) => {
                self.refresh();
                self.report(format!("Revoked paired device '{}'.", dev.device_name))
            }
            Ok(false) => self.report("Device was already revoked."),
            Err(e) => self.report(e),
        }
    }

    pub(super) fn copy_diagnostic(&mut self) -> WebAction {
        let Some(ref diag) = self.setup.failure_diag else {
            return self.report("No failure diagnostic to copy.");
        };
        let clean = scrub_secrets(
            &diag.to_copy_text(),
            &self.store_dir,
            self.active_pair_phrase.as_deref().map(String::as_str),
        );
        if unsafe { libc::isatty(1) } == 1 {
            let b64 = base64::engine::general_purpose::STANDARD.encode(clean.as_bytes());
            let mut out = std::io::stdout();
            let _ = write!(out, "\x1b]52;c;{b64}\x07");
            let _ = out.flush();
        }
        self.last_copied_diag = Some(clean);
        self.report("Copied scrubbed diagnostic to clipboard.")
    }

    pub(super) fn toggle_service(&mut self) -> WebAction {
        if self.status.running {
            self.request_service(setup::Service::Stop)
        } else {
            self.request_service(setup::Service::Start)
        }
    }

    pub(super) fn open_browser(&mut self) -> WebAction {
        match manage::open_authenticated(&self.store_dir, self.project_root.as_deref(), true, true)
        {
            Ok(val) => {
                self.refresh();
                let Some(url) = val["url"].as_str().filter(|s| !s.trim().is_empty()) else {
                    return self.report("Server did not report an active bound URL.");
                };
                self.last_open_url = Some(url.to_string());
                if val["launched"].as_bool() == Some(true) {
                    WebAction::Notice(format!("Opened {url} in browser"))
                } else {
                    WebAction::Notice(format!(
                        "Ready at {url} (browser launch unavailable — open URL directly)"
                    ))
                }
            }
            Err(e) => {
                let diag = WebFailureDiag::classify(
                    "Open browser",
                    "",
                    &e,
                    Some(&self.status),
                    &self.store_dir,
                    self.active_pair_phrase.as_deref().map(String::as_str),
                );
                self.setup.failure_diag = Some(diag);
                self.report(e)
            }
        }
    }

    pub(super) fn renew_certs(&mut self) -> WebAction {
        match manage::trigger_renew(&self.store_dir) {
            Ok(_) => WebAction::Notice("ACME renewal triggered".into()),
            Err(e) => self.report(e),
        }
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}
