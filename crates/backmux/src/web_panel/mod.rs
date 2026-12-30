//! Native floating Backmux Web & ACME Server window with checkable Local,
//! Proxy, Remote, and Advanced pages plus non-modal `?` help cards.
pub mod help_cards;
mod input;
mod guide;
mod edit;
mod setup;
mod render;

use crate::events::DirWatcher;
use crate::web::auth_config::WebAuthConfig;
use crate::web::manage;
use crate::web::state::{read_live_status, WebConfigFile, WebStatusFile};
use serde_json::Value;
use std::collections::BTreeSet;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};

pub const ROLE_NORMAL: u8 = 0;
pub const ROLE_DIM: u8 = 1;
pub const ROLE_ACCENT: u8 = 2;
pub const ROLE_SELECTED: u8 = 3;
pub const ROLE_TAB_ON: u8 = 4;
pub const ROLE_TAB_OFF: u8 = 5;
pub const ROLE_WARN: u8 = 9;
pub const ROLE_KEY: u8 = 10;
pub const ROLE_OK: u8 = 13;
pub const ROLE_ERR: u8 = 14;

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub role: u8,
    pub row: u16,
}

#[derive(Clone, Debug, Default)]
pub struct RenderedWeb {
    pub title: String,
    pub title_right: String,
    pub spans: Vec<Span>,
    pub cursor_row: i16,
    pub cursor_col: i16,
    pub cursor_visible: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WebAction {
    None,
    Redraw,
    Close,
    Notice(String),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Page {
    #[default]
    Local,
    Proxy,
    Remote,
    Advanced,
}

impl Page {
    pub const ALL: [Self; 4] = [Self::Local, Self::Proxy, Self::Remote, Self::Advanced];

    pub fn next(self) -> Self {
        match self {
            Self::Local => Self::Proxy,
            Self::Proxy => Self::Remote,
            Self::Remote => Self::Advanced,
            Self::Advanced => Self::Local,
        }
    }

    pub fn fields(self) -> &'static [Field] {
        match self {
            Self::Local => &[Field::LocalEnabled, Field::Lan, Field::LocalAddr, Field::LocalPort, Field::Password],
            Self::Proxy => &[
                Field::ProxyEnabled,
                Field::Password,
                Field::ProxyAddr,
                Field::ProxyPort,
                Field::TrustedProxies,
                Field::ProxyProtocol,
                Field::ProxyTls,
            ],
            Self::Remote => &[
                Field::RemoteEnabled,
                Field::Password,
                Field::Listen,
                Field::HttpsPort,
                Field::Certificate,
                Field::Domains,
                Field::PublicIp,
                Field::AcmeEnv,
                Field::AcmeEmail,
                Field::NoIpCert,
                Field::NoHttpRedirect,
                Field::ValidationPort,
                Field::PublicPort,
            ],
            Self::Advanced => Field::ADVANCED,
        }
    }
}

/// Editable fields across Local, Proxy, Remote, and Advanced views.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Mode,
    LocalEnabled,
    Lan,
    LocalAddr,
    LocalPort,
    ProxyEnabled,
    ProxyAddr,
    ProxyPort,
    TrustedProxies,
    ProxyProtocol,
    ProxyTls,
    RemoteEnabled,
    Password,
    Listen,
    HttpsPort,
    Certificate,
    Domains,
    PublicIp,
    AcmeEnv,
    AcmeEmail,
    NoIpCert,
    NoHttpRedirect,
    ValidationPort,
    PublicPort,
    CertPath,
    KeyPath,
}

impl Field {
    pub const ADVANCED: &'static [Self] = &[
        Self::LocalEnabled,
        Self::Lan,
        Self::LocalAddr,
        Self::LocalPort,
        Self::ProxyEnabled,
        Self::ProxyAddr,
        Self::ProxyPort,
        Self::TrustedProxies,
        Self::ProxyProtocol,
        Self::ProxyTls,
        Self::RemoteEnabled,
        Self::Password,
        Self::Listen,
        Self::HttpsPort,
        Self::Certificate,
        Self::Domains,
        Self::PublicIp,
        Self::AcmeEnv,
        Self::AcmeEmail,
        Self::NoIpCert,
        Self::NoHttpRedirect,
        Self::ValidationPort,
        Self::PublicPort,
        Self::CertPath,
        Self::KeyPath,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ValidationPort => "Validation port",
            Self::PublicPort => "Public HTTPS",
            Self::CertPath => "PEM chain",
            Self::KeyPath => "PEM key path",
            Self::Mode => "Modes",
            Self::Password => "Web password",
            Self::Lan => "LAN access",
            Self::LocalPort => "Local port",
            Self::ProxyPort => "Proxy port",
            Self::Certificate => "Certificate",
            Self::HttpsPort => "HTTPS port",
            Self::LocalEnabled => "Local mode",
            Self::LocalAddr => "Local IP",
            Self::ProxyEnabled => "Proxy mode",
            Self::ProxyAddr => "Proxy IP",
            Self::TrustedProxies => "Authorized IPs",
            Self::ProxyProtocol => "PROXY proto",
            Self::ProxyTls => "Proxy TLS",
            Self::RemoteEnabled => "Remote mode",
            Self::Listen => "HTTPS IP",
            Self::Domains => "Domains",
            Self::PublicIp => "Public IP",
            Self::AcmeEnv => "ACME",
            Self::AcmeEmail => "ACME Email",
            Self::NoIpCert => "IP Cert",
            Self::NoHttpRedirect => "HTTP->HTTPS",
        }
    }

    fn is_port(self) -> bool {
        matches!(self, Self::LocalPort | Self::ProxyPort | Self::HttpsPort)
    }

    fn is_endpoint(self) -> bool {
        self.is_port() || matches!(self, Self::LocalAddr | Self::ProxyAddr | Self::Listen)
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::LocalAddr | Self::LocalPort | Self::ProxyPort | Self::HttpsPort
                | Self::ProxyAddr
                | Self::Listen
                | Self::ValidationPort | Self::PublicPort | Self::CertPath | Self::KeyPath
                | Self::Domains
                | Self::PublicIp
                | Self::AcmeEmail
                | Self::TrustedProxies
        )
    }

    pub fn is_proxy_setting(self) -> bool {
        matches!(
            self,
            Self::ProxyAddr | Self::ProxyPort | Self::TrustedProxies | Self::ProxyProtocol | Self::ProxyTls
        )
    }

    pub fn is_remote_setting(self) -> bool {
        matches!(
            self,
            Self::Listen | Self::HttpsPort | Self::Certificate
                | Self::ValidationPort | Self::PublicPort | Self::CertPath | Self::KeyPath
                | Self::Domains
                | Self::PublicIp
                | Self::AcmeEnv
                | Self::AcmeEmail
                | Self::NoIpCert
                | Self::NoHttpRedirect
        )
    }
}

pub struct WebPanel {
    pub(super) store_dir: PathBuf,
    pub(super) project_root: Option<PathBuf>,
    pub(super) open: bool,
    pub(super) watcher: Option<DirWatcher>,
    pub(super) config: WebConfigFile,
    pub(super) status: WebStatusFile,
    pub(super) auth_configured: bool,
    setup: setup::Setup,
    pub(super) todo_summary: Value,
    pub(super) page: Page,
    pub(super) sel: usize,
    pub(super) scroll: usize,
    pub(super) editing: Option<Field>,
    pub(super) edit_buf: String,
    edit_cursor: usize,
    pub(super) help_mode: bool,
    pub(super) active_help: Option<Field>,
    pub(super) last_rows: usize,
    pub(super) last_cols: usize,
    pub(super) notice: Option<String>,
}

impl WebPanel {
    pub fn new(store_dir: PathBuf, project_root: Option<PathBuf>) -> Self {
        let mut panel = Self {
            store_dir,
            project_root,
            open: false,
            watcher: Some(DirWatcher::new()),
            config: WebConfigFile::default(),
            status: WebStatusFile::default(),
            auth_configured: false,
            setup: setup::Setup::default(),
            todo_summary: Value::Null,
            page: Page::Local,
            sel: 0,
            scroll: 0,
            editing: None,
            edit_buf: String::new(),
            edit_cursor: 0,
            help_mode: false,
            active_help: None,
            last_rows: 20,
            last_cols: 76,
            notice: None,
        };
        panel.arm_watch();
        panel.refresh();
        if !panel.config.is_local_enabled() && panel.config.is_remote_enabled() {
            panel.page = Page::Remote;
        }
        panel
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn running(&self) -> bool {
        self.status.running
    }

    pub fn watch_fd(&self) -> RawFd {
        self.setup.fd().unwrap_or_else(|| self.watcher.as_ref().map_or(-1, DirWatcher::fd))
    }

    pub fn arm_watch(&mut self) {
        let web_dir = self.store_dir.join("web");
        let _ = std::fs::create_dir_all(&web_dir);
        if let Some(w) = self.watcher.as_mut() {
            let mut dirs = BTreeSet::new();
            dirs.insert(web_dir);
            w.sync_dirs(&dirs);
        }
    }

    pub fn on_ready(&mut self) -> bool {
        if self.setup.fd().is_some() { return self.finish_job(); }
        let Some(w) = self.watcher.as_mut() else {
            return false;
        };
        if !w.drain() {
            return false;
        }
        self.arm_watch();
        self.refresh();
        self.open
    }

    pub fn toggle(&mut self, cwd: Option<&Path>) {
        if let Some(c) = cwd {
            self.project_root = Some(c.to_path_buf());
        }
        self.cancel_edit();
        self.open = !self.open;
        if self.open {
            self.editing = None;
            self.arm_watch();
            self.refresh();
        }
    }

    pub fn show(&mut self, cwd: Option<&Path>) {
        self.cancel_edit();
        if let Some(c) = cwd {
            self.project_root = Some(c.to_path_buf());
        }
        self.open = true;
        self.editing = None;
        self.arm_watch();
        self.refresh();
    }

    pub fn hide(&mut self) {
        self.setup.guide = None;
        self.setup.preview = None;
        self.cancel_edit();
        self.open = false;
        self.editing = None;
        self.help_mode = false;
        self.active_help = None;
    }

    pub fn close_help_card(&mut self) {
        self.active_help = None;
    }

    pub fn refresh(&mut self) {
        self.config = WebConfigFile::load(&self.store_dir);
        self.status = read_live_status(&self.store_dir);
        if matches!((self.status.running, self.notice.as_deref()),
            (true, Some("Server stopped")) | (false, Some("Server started"))) {
            self.notice = None;
        }
        if self.open {
            self.setup.addresses = crate::web::lan_ca::local_interface_ips(true);
            let auth = WebAuthConfig::load(&self.store_dir);
            self.setup.oidc = auth.oidc_configured();
            self.auth_configured = auth.has_any_auth();
            self.setup.password_set = auth.spake2.is_some();
            let snap = manage::read_status_snapshot(&self.store_dir, self.project_root.as_deref());
            self.todo_summary = snap["todo"].clone();
        }
    }

    pub(super) fn field_dimmed(&self, field: Field) -> bool {
        if matches!(field, Field::LocalAddr | Field::LocalPort | Field::Lan) && !self.config.is_local_enabled() {
            return true;
        }
        if field.is_proxy_setting() && !self.config.is_proxy_enabled() {
            return true;
        }
        if field.is_remote_setting() && !self.config.is_remote_enabled() {
            return true;
        }
        false
    }

    pub(super) fn field_value(&self, field: Field) -> String {
        let onoff = |b: bool| if b { "[x] on" } else { "[ ] off" }.to_string();
        match field {
            Field::Mode => self.config.mode.as_str().into(),
            Field::LocalEnabled => onoff(self.config.is_local_enabled()),
            Field::Lan => onoff(self.config.lan_addr.is_some()),
            Field::Password => self.password_label(),
            Field::LocalAddr | Field::LocalPort | Field::ProxyAddr | Field::ProxyPort
            | Field::Listen | Field::HttpsPort => self.endpoint_value(field),
            Field::ProxyEnabled => onoff(self.config.is_proxy_enabled()),
            Field::TrustedProxies => self.config.trusted_proxies.join(", "),
            Field::ProxyProtocol => onoff(self.config.proxy_protocol),
            Field::ProxyTls => onoff(self.config.proxy_tls),
            Field::RemoteEnabled => onoff(self.config.is_remote_enabled()),
            Field::ValidationPort => self.config.http_addr.parse::<std::net::SocketAddr>().map(|a| a.port().to_string()).unwrap_or_default(),
            Field::PublicPort => self.config.external_https_port.map(|p|p.to_string()).unwrap_or_default(),
            Field::CertPath => self.config.tls_cert.clone().unwrap_or_default(),
            Field::KeyPath => self.config.tls_key.clone().unwrap_or_default(),
            Field::Certificate if self.config.tls_cert.is_some() || self.config.tls_key.is_some() => "Manual PEM (Advanced)".into(),
            Field::Certificate => if self.config.self_signed {
                "LAN only (HTTPS)".into()
            } else {
                format!("ACME (also binds HTTP {})", self.config.http_addr)
            },
            Field::Domains => self.config.domains.join(", "),
            Field::PublicIp => self.config.public_ip.clone().unwrap_or_default(),
            Field::AcmeEnv => if self.config.acme_production { "production" } else { "staging" }.into(),
            Field::AcmeEmail => self.config.acme_email.clone().unwrap_or_default(),
            Field::NoIpCert => onoff(!self.config.no_ip_cert),
            Field::NoHttpRedirect => onoff(!self.config.no_http_redirect),
        }
    }

    pub(super) fn save_config(&mut self, restart_if_running: bool) -> WebAction {
        self.config.sync_legacy_mode();
        if let Err(e) = self.config.validate().and_then(|_| self.config.save(&self.store_dir)) {
            self.refresh();
            return self.report(e);
        }
        if self.status.running && restart_if_running {
            let enabled = self.config.is_local_enabled() || self.config.is_remote_enabled() || self.config.is_proxy_enabled();
            self.request_service(if enabled { setup::Service::Restart } else { setup::Service::Stop })
        } else {
            self.report(if self.status.running { "Saved. Press R to restart and apply." } else { "Saved. Press s to start." })
        }
    }

    pub(super) fn toggle_service(&mut self) -> WebAction {
        self.request_service(if self.status.running { setup::Service::Stop } else { setup::Service::Start })
    }

    pub(super) fn restart_service(&mut self) -> WebAction {
        self.request_service(setup::Service::Restart)
    }

    pub(super) fn open_browser(&mut self) -> WebAction {
        match manage::open_authenticated(&self.store_dir, self.project_root.as_deref(), true, true) {
            Ok(val) => {
                self.refresh();
                let url = val["url"].as_str().unwrap_or("http://127.0.0.1:8787");
                if val["launched"].as_bool() == Some(true) {
                    WebAction::Notice(format!("Opened {url} in browser"))
                } else {
                    WebAction::Notice(format!("Ready at {url} (browser launch unavailable)"))
                }
            }
            Err(e) => self.report(e),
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
