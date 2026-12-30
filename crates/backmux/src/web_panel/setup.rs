//! Direct access settings and one in-flight Server operation. The compositor
//! watches the completion socket instead of waiting for password derivation,
//! process startup or shutdown. Directory events queue until it switches back.
use super::{Field, Page, WebAction, WebPanel};
use crate::web::{
    auth_config::{is_lan_or_loopback, is_loopback_ip, WebAuthConfig},
    manage,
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
type Outcome = Result<Completion, String>;

struct Job {
    ready: UnixStream,
    result: oneshot::Receiver<Outcome>,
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
    pub(super) preview: Option<crate::web::windows::Plan>,
    pub(super) guide: Option<usize>,
    pub(super) oidc: bool,
    pub(super) failure: Option<String>,
    pub(super) password_set: bool,
    pub(super) replace: bool,
    pub(super) addresses: Vec<IpAddr>,
    first: Option<Zeroizing<String>>,
    resume: Option<Service>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Service {
    Start,
    Stop,
    Restart,
}

impl Setup {
    pub(super) fn fd(&self) -> Option<RawFd> {
        self.job.as_ref().map(|j| j.ready.as_raw_fd())
    }
}

impl WebPanel {
    pub(super) fn report(&mut self, message: impl Into<String>) -> WebAction {
        let message = message.into();
        self.notice = Some(message.clone());
        WebAction::Notice(message)
    }

    pub(super) fn run_job(
        &mut self,
        message: &str,
        work: impl FnOnce() -> Outcome + Send + 'static,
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
            ready,
            task,
            result,
        });
        self.setup.failure = None;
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
            Err(_) => Err("Server operation interrupted".into()),
        };
        self.setup.job = None;
        self.refresh();
        match result {
            Ok(Completion::Message(message)) => self.notice = Some(message),
            Ok(Completion::Preview(plan)) => {
                self.setup.preview = Some(plan);
                self.notice = None;
            }
            Err(reason) => {
                self.setup.failure = Some(reason);
                self.notice = None;
            }
        }
        self.open
    }

    pub(super) fn cancel_edit(&mut self) {
        self.editing = None;
        self.edit_buf.zeroize();
        self.setup.first = None;
        self.setup.resume = None;
        self.setup.replace = false;
    }

    pub(super) fn begin_password(&mut self, resume: Option<Service>) -> WebAction {
        self.cancel_edit();
        if !self.page.fields().contains(&Field::Password) {
            self.page = Page::Local;
        }
        self.sel = self
            .page
            .fields()
            .iter()
            .position(|f| *f == Field::Password)
            .unwrap_or(0);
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
        } else if self.config.lan_addr.is_some()
            || self.config.is_remote_enabled()
            || (self.config.is_proxy_enabled() && !self.auth_configured)
        {
            "[Set password]   Required for network access".into()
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
                    self.cancel_edit();
                    let dir = self.store_dir.clone();
                    let project = self.project_root.clone();
                    return self.run_job("Saving password…", move || {
                        WebAuthConfig::set_password(&dir, &value)?;
                        if let Some(action) = resume {
                            return service(action, &dir, project.as_deref());
                        }
                        Ok("Password saved".into())
                    });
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

    pub(super) fn endpoint(&self, field: Field) -> Result<SocketAddr, String> {
        let raw = match field {
            Field::LocalAddr | Field::LocalPort | Field::Lan => {
                if let Some(addr) = self.config.lan_addr {
                    return Ok(addr);
                }
                &self.config.http_only_addr
            }
            Field::ProxyAddr | Field::ProxyPort => &self.config.proxy_addr,
            Field::Listen | Field::HttpsPort => &self.config.https_addr,
            _ => return Err("Select an IP or port".into()),
        };
        raw.parse()
            .map_err(|_| "Invalid saved listener address".into())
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

    pub(super) fn update_endpoint(&mut self, field: Field, raw: &str) -> WebAction {
        let mut addr = match self.endpoint(field) {
            Ok(a) => a,
            Err(e) => return self.report(e),
        };
        if field.is_port() {
            let Ok(port @ 1..=65535) = raw.parse::<u16>() else {
                return self.report("Invalid port. Use 1 to 65535.");
            };
            addr.set_port(port);
        } else {
            let Ok(ip) = raw.parse::<IpAddr>() else {
                return self.report("Invalid IP. Enter an IPv4 or IPv6 address without a port.");
            };
            addr.set_ip(ip);
        }
        self.cancel_edit();
        match field {
            Field::LocalAddr | Field::LocalPort | Field::Lan => {
                if is_loopback_ip(addr.ip()) {
                    self.config.http_only_addr = addr.to_string();
                    self.config.lan_addr = None;
                } else {
                    self.config.lan_addr = Some(addr);
                    self.config.http_only_addr = format!("127.0.0.1:{}", addr.port());
                }
            }
            Field::ProxyAddr | Field::ProxyPort => self.config.proxy_addr = addr.to_string(),
            _ => self.config.https_addr = addr.to_string(),
        }
        self.save_config(false)
    }

    pub(super) fn direct_url(&self) -> String {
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
            .unwrap_or_else(|| format!("https://<server-ip>:{}", addr.port()))
    }

    pub(super) fn request_service(&mut self, action: Service) -> WebAction {
        if action != Service::Stop {
            if self.config.is_local_enabled()
                && self.config.lan_addr.is_none()
                && self
                    .endpoint(Field::LocalAddr)
                    .is_ok_and(|a| !is_loopback_ip(a.ip()))
            {
                return self.report("Choose LAN access or set Local IP to 127.0.0.1.");
            }
            let needs_password = (!self.setup.password_set
                && ((self.config.is_local_enabled() && self.config.lan_addr.is_some())
                    || self.config.is_remote_enabled()))
                || (self.config.is_proxy_enabled() && !self.auth_configured);
            if needs_password {
                return self.begin_password(Some(action));
            }
        }
        let dir = self.store_dir.clone();
        let project = self.project_root.clone();
        let msg = match action {
            Service::Stop => "Stopping…",
            Service::Start => "Starting…",
            Service::Restart => "Restarting…",
        };
        self.run_job(msg, move || service(action, &dir, project.as_deref()))
    }
}

fn service(action: Service, dir: &std::path::Path, project: Option<&std::path::Path>) -> Outcome {
    match action {
        Service::Restart => manage::restart_service(dir, project).map(|_| "Server restarted".into()),
        Service::Start => manage::start_service(dir, project, None).map(|_| "Server started".into()),
        Service::Stop => manage::stop_service(dir).map(|_| "Server stopped".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::state::WebConfigFile;

    #[test]
    fn lan_is_one_https_socket_and_edits_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);
        panel.update_endpoint(Field::LocalPort, "8443");
        panel.update_endpoint(Field::LocalAddr, "10.20.30.247");
        panel.update_endpoint(Field::LocalPort, "65536");
        assert!(panel.notice.as_ref().unwrap().contains("Invalid port"));
        let cfg = WebConfigFile::load(dir.path());
        assert_eq!(cfg.to_cli_args(None), ["--https-addr", "10.20.30.247:8443", "--self-signed"]);
        panel.update_endpoint(Field::LocalAddr, "0.0.0.0");
        let mut reopened = WebPanel::new(dir.path().to_owned(), None);
        reopened.show(None);
        assert_eq!(reopened.endpoint_value(Field::LocalAddr), "0.0.0.0");
        assert_eq!(reopened.endpoint_value(Field::LocalPort), "8443");
        reopened.update_endpoint(Field::LocalAddr, "::1");
        assert_eq!(reopened.config.to_cli_args(None), ["--http-only", "[::1]:8443"]);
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
        assert!(panel.render(18, 74).spans.iter().all(|s| !s.text.contains("test-only-secret")));
        panel.handle_key(b"\r");
        panel.handle_key(b"different");
        panel.handle_key(b"\r");
        assert!(panel.notice.as_ref().unwrap().contains("differ"));
        panel.handle_key(b"another-value");
        panel.handle_key(b"\x1b");
        assert!(panel.edit_buf.is_empty() && panel.setup.first.is_none());
        assert!(panel.setup.resume.is_none() && panel.setup.job.is_none());
        assert!(WebAuthConfig::load(dir.path()).spake2.is_none());
    }

    #[test]
    fn remote_lan_skips_acme_and_keeps_the_selected_port() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);
        panel.handle_key(b"3");
        panel.config.remote_enabled = Some(true);
        panel.update_endpoint(Field::HttpsPort, "8443");
        panel.update_endpoint(Field::Listen, "10.20.30.247");
        panel.sel = panel.page.fields().iter().position(|&f| f == Field::Certificate).unwrap();
        panel.handle_key(b" ");
        let cfg = WebConfigFile::load(dir.path());
        let args = crate::web::server::parse_args(&cfg.to_cli_args(None)).unwrap();
        assert!(args.self_signed && args.remote_enabled);
        assert_eq!(args.https_addr.to_string(), "10.20.30.247:8443");
        panel.setup.failure = Some("ACME needs HTTP port 80. Permission denied.".into());
        panel.handle_key(b"r");
        assert!(panel.render(18, 74).spans.iter().any(|s| s.text.contains("Permission denied")));
    }

    #[test]
    fn proxy_only_without_auth_prompts_for_password_on_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut panel = WebPanel::new(dir.path().to_owned(), None);
        panel.show(None);
        panel.config.local_enabled = Some(false);
        panel.config.proxy_enabled = Some(true);
        panel.config.trusted_proxies = vec!["127.0.0.1".into()];
        panel.handle_key(b"s");
        assert_eq!(panel.editing, Some(Field::Password));
        assert!(panel.setup.resume == Some(Service::Start));
    }
}
