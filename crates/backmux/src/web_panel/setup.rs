//! Non-blocking service job runner, endpoint updates, retry-in-place validation,
//! Guided scope transitions, and masked `SPAKE2+` password setup (`A1`–`A3`).
use super::edit::parse_host_or_endpoint;
use super::{Field, GuidedScope, Page, RowItem, WebAction, WebPanel};
use crate::web::{
    auth_config::{is_lan_or_loopback, is_loopback_ip, WebAuthConfig},
    diag::WebFailureDiag,
    manage,
    state::WebConfigFile,
};
use std::net::{IpAddr, SocketAddr};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use tokio::sync::oneshot;
use zeroize::{Zeroize, Zeroizing};

pub(super) enum Completion {
    Message(String),
    Preview(crate::web::windows::Plan),
}
impl From<&str> for Completion {
    fn from(s: &str) -> Self {
        Self::Message(s.into())
    }
}
type JobResult = Result<String, Box<WebFailureDiag>>;

struct Job {
    label: &'static str,
    ready: UnixStream,
    result: oneshot::Receiver<Result<Completion, Box<WebFailureDiag>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Default)]
pub(super) struct Setup {
    job: Option<Job>,
    pub(super) failure_diag: Option<WebFailureDiag>,
    pub(super) preview: Option<crate::web::windows::Plan>,
    pub(super) guide: Option<usize>,
    pub(super) oidc: bool,
    pub(super) password_set: bool,
    pub(super) replace: bool,
    pub(super) addresses: Vec<IpAddr>,
    first: Option<Zeroizing<String>>,
    resume: Option<Service>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Service {
    Start,
    Stop,
    ApplyRestart,
}

impl Setup {
    pub(super) fn fd(&self) -> Option<RawFd> {
        self.job.as_ref().map(|j| j.ready.as_raw_fd())
    }

    pub(super) fn in_flight_label(&self) -> Option<&'static str> {
        self.job.as_ref().map(|j| j.label)
    }
}

impl WebPanel {
    pub(super) fn report(&mut self, message: impl Into<String>) -> WebAction {
        let message = message.into();
        self.notice = Some(message.clone());
        WebAction::Notice(message)
    }

    pub(super) fn in_flight_label(&self) -> Option<&'static str> {
        self.setup.in_flight_label()
    }

    fn run_job(
        &mut self,
        op: Service,
        message: &str,
        work: impl FnOnce() -> JobResult + Send + 'static,
    ) -> WebAction {
        let label = match op {
            Service::Start => "Starting…",
            Service::Stop => "Stopping…",
            Service::ApplyRestart => "Restarting…",
        };
        self.run_named_job(label, message, work)
    }

    pub(super) fn run_named_job(
        &mut self,
        label: &'static str,
        message: &str,
        work: impl FnOnce() -> JobResult + Send + 'static,
    ) -> WebAction {
        self.run_completion_job(label, message, move || work().map(Completion::Message))
    }

    pub(super) fn run_completion_job(
        &mut self,
        label: &'static str,
        message: &str,
        work: impl FnOnce() -> Result<Completion, Box<WebFailureDiag>> + Send + 'static,
    ) -> WebAction {
        if self.setup.job.is_some() {
            return WebAction::None;
        }
        let (ready, done) = match UnixStream::pair() {
            Ok(pair) => pair,
            Err(e) => return self.report(e.to_string()),
        };
        let (tx, result) = oneshot::channel();
        let task = crate::http_client::runtime().spawn_blocking(move || {
            if !tx.is_closed() {
                let _ = tx.send(work());
            }
            drop(done);
        });
        self.setup.job = Some(Job {
            label,
            ready,
            result,
            task,
        });
        self.setup.failure_diag = None;
        self.diag_scroll = 0;
        self.notice = Some(message.into());
        WebAction::Redraw
    }

    pub(super) fn finish_job(&mut self) -> bool {
        let Some(job) = self.setup.job.as_mut() else {
            return false;
        };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Err(_) => Err(Box::new(WebFailureDiag::classify(
                "Service operation",
                "",
                "Server operation interrupted.",
                Some(&self.status),
                &self.store_dir,
                None,
            ))),
        };
        self.setup.job = None;
        self.refresh();
        match result {
            Ok(Completion::Preview(plan)) => {
                self.setup.failure_diag = None;
                self.setup.preview = Some(plan);
                self.notice = None;
            }
            Ok(Completion::Message(message)) => {
                self.setup.failure_diag = None;
                self.notice = Some(message);
            }
            Err(diag) => {
                self.notice = Some(diag.cause.clone());
                self.setup.failure_diag = Some(*diag);
                self.diag_scroll = 0;
            }
        }
        self.open
    }

    pub(super) fn cancel_edit(&mut self) {
        self.editing = None;
        self.edit_buf.zeroize();
        self.edit_cursor = 0;
        self.in_bracketed_paste = false;
        self.setup.first = None;
        self.setup.resume = None;
        self.setup.replace = false;
    }

    pub(super) fn begin_password(&mut self, resume: Option<Service>) -> WebAction {
        self.cancel_edit();
        let rows = self.visible_rows();
        if let Some(pos) = rows
            .iter()
            .position(|r| *r == RowItem::Field(Field::Password))
        {
            self.sel = pos;
        } else {
            self.page = Page::Guided;
            let rows = self.visible_rows();
            self.sel = rows
                .iter()
                .position(|r| *r == RowItem::Field(Field::Password))
                .unwrap_or(0);
        }
        self.editing = Some(Field::Password);
        self.setup.resume = resume;
        self.notice = None;
        WebAction::Redraw
    }

    pub(super) fn password_label(&self) -> String {
        if self.editing == Some(Field::Password) {
            let label = if self.setup.first.is_some() {
                "Confirm"
            } else {
                "New"
            };
            format!(
                "{label}  {}_",
                "*".repeat(self.edit_buf.chars().count().min(32))
            )
        } else if self.setup.password_set {
            "Set   [Change]".into()
        } else if (self.draft.is_remote_enabled() || self.draft.is_proxy_enabled())
            && !self.auth_configured
        {
            "[Set password]   Required for network access".into()
        } else if self.auth_configured {
            "[Set password]   Optional (sign-in already configured)".into()
        } else if self.draft.lan_addr.is_some() {
            if self.lan_pairing_enabled {
                "[Set password]   Optional (7-word pairing enabled)".into()
            } else {
                "[Set password]   Required (or press p to Pair device)".into()
            }
        } else {
            "[Set password]   Optional on this computer".into()
        }
    }

    pub(super) fn password_key(&mut self, key: &[u8]) -> WebAction {
        match key {
            b"\x1b" => {
                self.cancel_edit();
                self.notice = None;
            }
            b"\x15" => self.edit_buf.zeroize(),
            b"\x7f" | b"\x08" => {
                self.edit_buf.pop();
            }
            b"\r" | b"\n" => {
                let value = Zeroizing::new(std::mem::take(&mut self.edit_buf));
                if let Some(first) = self.setup.first.take() {
                    if *first != *value {
                        return self.report("Passwords differ. Enter a new password.");
                    }
                    let resume = self.setup.resume.take();
                    let draft = self.draft.clone();
                    self.cancel_edit();
                    let dir = self.store_dir.clone();
                    let project = self.project_root.clone();
                    return self.run_job(
                        resume.unwrap_or(Service::Start),
                        "Saving password…",
                        move || {
                            WebAuthConfig::set_password(&dir, &value).map_err(|e| {
                                Box::new(WebFailureDiag::classify(
                                    "Save password",
                                    "",
                                    &e,
                                    None,
                                    &dir,
                                    None,
                                ))
                            })?;
                            if let Some(action) = resume {
                                return execute_service_op(action, &dir, project.as_deref(), draft);
                            }
                            Ok("Password saved".into())
                        },
                    );
                }
                if value.chars().count() < 8 {
                    return self.report("Use at least 8 characters.");
                }
                self.setup.first = Some(value);
                self.notice = None;
            }
            _ => {
                if let Ok(s) = std::str::from_utf8(key) {
                    if !s.chars().any(char::is_control) {
                        self.edit_buf.push_str(s);
                    }
                }
            }
        }
        WebAction::Redraw
    }

    pub(super) fn set_guided_scope(&mut self, scope: GuidedScope) -> WebAction {
        let cur_local = self
            .endpoint(Field::LocalAddr)
            .unwrap_or_else(|_| "127.0.0.1:8787".parse().unwrap());
        match scope {
            GuidedScope::ThisComputer => {
                self.draft.local_enabled = Some(true);
                self.draft.remote_enabled = Some(false);
                let host = if is_loopback_ip(cur_local.ip()) {
                    cur_local.ip()
                } else {
                    IpAddr::from([127, 0, 0, 1])
                };
                self.draft.lan_addr = None;
                self.draft.http_only_addr = SocketAddr::new(host, cur_local.port()).to_string();
            }
            GuidedScope::LocalNetwork => {
                self.draft.local_enabled = Some(true);
                self.draft.remote_enabled = Some(false);
                let host = match self.draft.lan_addr {
                    Some(sa) if !is_loopback_ip(sa.ip()) => sa.ip(),
                    _ if !is_loopback_ip(cur_local.ip()) => cur_local.ip(),
                    _ => IpAddr::from([0, 0, 0, 0]),
                };
                self.draft.lan_addr = Some(SocketAddr::new(host, cur_local.port()));
            }
            GuidedScope::Internet => {
                self.draft.remote_enabled = Some(true);
                if self.draft.lan_addr.is_some() {
                    self.draft.lan_addr = None;
                    self.draft.local_enabled = Some(false);
                }
            }
        }
        self.mark_draft_edited();
        WebAction::Redraw
    }

    pub(super) fn endpoint(&self, field: Field) -> Result<SocketAddr, String> {
        let raw = match field {
            Field::LocalAddr | Field::LocalPort | Field::Lan => {
                if let Some(addr) = self.draft.lan_addr {
                    return Ok(addr);
                }
                &self.draft.http_only_addr
            }
            Field::ProxyAddr | Field::ProxyPort => &self.draft.proxy_addr,
            Field::Listen | Field::HttpsPort => &self.draft.https_addr,
            _ => return Err("Select an IP or port".into()),
        };
        raw.parse().map_err(|_| "Invalid listener address".into())
    }

    pub(super) fn endpoint_value(&self, field: Field) -> String {
        let Ok(addr) = self.endpoint(field) else {
            return String::new();
        };
        if field.is_port() {
            addr.port().to_string()
        } else {
            addr.ip().to_string()
        }
    }

    /// Update an IP or port in `self.draft` (supporting full-endpoint paste `0.0.0.0:8787`
    /// and `[::1]:8787`). On invalid input, keeps `self.editing` active for retry in place!
    pub(super) fn update_endpoint(&mut self, field: Field, raw: &str) -> WebAction {
        let mut addr = match self.endpoint(field) {
            Ok(a) => a,
            Err(e) => return self.report(e),
        };
        if field.is_port() {
            let Ok(port @ 1..=65535) = raw.trim().parse::<u16>() else {
                self.setup.replace = false;
                return self.report("Invalid port. Enter 1 to 65535 (or Esc to cancel).");
            };
            addr.set_port(port);
        } else {
            match parse_host_or_endpoint(raw, addr.port()) {
                Ok(parsed) => addr = parsed,
                Err(msg) => {
                    self.setup.replace = false;
                    return self.report(msg);
                }
            }
        }
        self.cancel_edit();
        match field {
            Field::LocalAddr | Field::LocalPort | Field::Lan => {
                if is_loopback_ip(addr.ip()) {
                    self.draft.http_only_addr = addr.to_string();
                    self.draft.lan_addr = None;
                } else {
                    self.draft.lan_addr = Some(addr);
                    self.draft.http_only_addr = format!("127.0.0.1:{}", addr.port());
                }
            }
            Field::ProxyAddr | Field::ProxyPort => self.draft.proxy_addr = addr.to_string(),
            _ => self.draft.https_addr = addr.to_string(),
        }
        self.mark_draft_edited();
        WebAction::Redraw
    }

    pub(super) fn draft_preview_url(&self) -> String {
        if self.draft.is_remote_enabled() {
            if let Some(d) = self.draft.domains.first() {
                return format!("https://{d}");
            }
            return format!("https://{}", self.draft.https_addr);
        }
        let Ok(addr) = self.endpoint(Field::LocalAddr) else {
            return String::new();
        };
        if is_loopback_ip(addr.ip()) {
            return format!("http://{addr}");
        }
        if !addr.ip().is_unspecified() {
            return format!("https://{addr}");
        }
        self.setup
            .addresses
            .iter()
            .filter(|ip| {
                ip.is_ipv4() == addr.is_ipv4() && is_lan_or_loopback(**ip) && !is_loopback_ip(**ip)
            })
            .map(|ip| format!("https://{}", SocketAddr::new(*ip, addr.port())))
            .next()
            .unwrap_or_else(|| format!("https://<lan-ip>:{}", addr.port()))
    }

    pub(super) fn request_service(&mut self, action: Service) -> WebAction {
        if action != Service::Stop {
            let lan_pair_ok = self.lan_pairing_enabled
                && self.draft.is_local_enabled()
                && self.draft.lan_addr.is_some()
                && !self.draft.is_remote_enabled();
            let needs_password = !self.auth_configured
                && ((self.draft.is_local_enabled()
                    && self.draft.lan_addr.is_some()
                    && !lan_pair_ok)
                    || self.draft.is_remote_enabled()
                    || self.draft.is_proxy_enabled());
            if needs_password {
                return self.begin_password(Some(action));
            }
        }
        let dir = self.store_dir.clone();
        let project = self.project_root.clone();
        let draft = self.draft.clone();
        let msg = match action {
            Service::Stop => "Stopping…",
            Service::Start => "Starting…",
            Service::ApplyRestart => "Applying & restarting…",
        };
        self.run_job(action, msg, move || {
            execute_service_op(action, &dir, project.as_deref(), draft)
        })
    }
}

fn execute_service_op(
    action: Service,
    dir: &std::path::Path,
    project: Option<&std::path::Path>,
    draft: WebConfigFile,
) -> JobResult {
    match action {
        Service::ApplyRestart => {
            manage::apply_config_transaction(dir, project, draft, false).map(|(_, m)| m)
        }
        Service::Start => {
            manage::apply_config_transaction(dir, project, draft, true).map(|(_, m)| m)
        }
        Service::Stop => manage::stop_service(dir)
            .map(|_| "Server stopped".into())
            .map_err(|e| Box::new(WebFailureDiag::classify("Stop", "", &e, None, dir, None))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guided_and_advanced_preserve_custom_endpoints_and_reopen_apply() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);

        // Separate port + IP edits, plus invalid port retry-in-place.
        panel.update_endpoint(Field::LocalPort, "8443");
        panel.update_endpoint(Field::LocalAddr, "10.20.30.247");
        panel.editing = Some(Field::LocalPort);
        panel.edit_buf = "65536".into();
        panel.update_endpoint(Field::LocalPort, "65536");
        assert_eq!(
            panel.editing,
            Some(Field::LocalPort),
            "must keep editing for retry in place"
        );
        assert!(panel.notice.as_ref().unwrap().contains("Invalid port"));
        panel.cancel_edit();

        // Switch Guided <-> Advanced without losing unapplied custom values.
        panel.handle_key(b"2");
        assert_eq!(panel.page, Page::Advanced);
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "10.20.30.247");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "8443");

        // Close and reopen before pressing Apply -> draft is preserved!
        panel.hide();
        panel.show(None);
        assert!(panel.has_pending_changes());
        panel.handle_key(b"a");
        assert!(!panel.has_pending_changes());
        let cfg = WebConfigFile::load(dir.path());
        assert_eq!(
            cfg.to_cli_args(None),
            ["--https-addr", "10.20.30.247:8443", "--self-signed"]
        );

        // Full-endpoint paste for wildcard and bracketed IPv6.
        panel.update_endpoint(Field::LocalAddr, "0.0.0.0:8787");
        assert_eq!(panel.endpoint_value(Field::LocalAddr), "0.0.0.0");
        assert_eq!(panel.endpoint_value(Field::LocalPort), "8787");
        panel.handle_key(b"1");
        assert_eq!(panel.guided_scope(), GuidedScope::LocalNetwork);
        panel.update_endpoint(Field::LocalAddr, "[::1]:9091");
        assert_eq!(panel.guided_scope(), GuidedScope::ThisComputer);
        panel.handle_key(b"a");
        assert_eq!(
            WebConfigFile::load(dir.path()).to_cli_args(None),
            ["--http-only", "[::1]:9091"]
        );
    }

    #[test]
    fn password_cancel_and_mismatch_never_start_or_save() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);
        panel.update_endpoint(Field::Lan, "0.0.0.0");
        panel.handle_key(b"s");
        assert_eq!(panel.editing, Some(Field::Password));
        panel.handle_key(b"test-only-secret");
        assert!(panel
            .render(18, 74)
            .spans
            .iter()
            .all(|s| !s.text.contains("test-only-secret")));
        panel.handle_key(b"\r");
        panel.handle_key(b"different");
        panel.handle_key(b"\r");
        assert!(panel.notice.as_ref().unwrap().contains("differ"));
        panel.handle_key(b"another-value");
        panel.handle_key(b"\x1b");
        assert!(panel.edit_buf.is_empty() && panel.setup.job.is_none());
        assert!(WebAuthConfig::load(dir.path()).spake2.is_none());
    }

    #[test]
    fn remote_lan_skips_acme_and_keeps_the_selected_port() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);
        panel.handle_key(b"2");
        panel.draft.remote_enabled = Some(true);
        panel.draft.local_enabled = Some(false);
        panel.update_endpoint(Field::HttpsPort, "8443");
        panel.update_endpoint(Field::Listen, "10.20.30.247");
        panel.draft.self_signed = true;
        panel.mark_draft_edited();
        panel.handle_key(b"a");
        let cfg = WebConfigFile::load(dir.path());
        let args = crate::web::server::parse_args(&cfg.to_cli_args(None)).unwrap();
        assert!(args.self_signed && args.remote_enabled);
        assert_eq!(args.https_addr.to_string(), "10.20.30.247:8443");
    }

    #[test]
    fn proxy_only_without_auth_prompts_for_password_on_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);
        panel.draft.local_enabled = Some(false);
        panel.draft.proxy_enabled = Some(true);
        panel.draft.trusted_proxies = vec!["127.0.0.1".into()];
        panel.handle_key(b"s");
        assert_eq!(panel.editing, Some(Field::Password));
    }
}
