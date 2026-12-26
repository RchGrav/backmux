//! Native floating Backmux Web & ACME Server window with checkable Local,
//! Proxy, Remote, and Advanced pages plus non-modal `?` help cards.
pub mod help_cards;
mod input;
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
            Self::Local => &[Field::LocalEnabled, Field::LocalAddr],
            Self::Proxy => &[
                Field::ProxyEnabled,
                Field::ProxyAddr,
                Field::TrustedProxies,
                Field::ProxyProtocol,
                Field::ProxyTls,
            ],
            Self::Remote => &[
                Field::RemoteEnabled,
                Field::Listen,
                Field::Domains,
                Field::PublicIp,
                Field::AcmeEnv,
                Field::AcmeEmail,
                Field::NoIpCert,
                Field::NoHttpRedirect,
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
    LocalAddr,
    ProxyEnabled,
    ProxyAddr,
    TrustedProxies,
    ProxyProtocol,
    ProxyTls,
    RemoteEnabled,
    Listen,
    Domains,
    PublicIp,
    AcmeEnv,
    AcmeEmail,
    NoIpCert,
    NoHttpRedirect,
}

impl Field {
    pub const ADVANCED: &'static [Self] = &[
        Self::LocalEnabled,
        Self::LocalAddr,
        Self::ProxyEnabled,
        Self::ProxyAddr,
        Self::TrustedProxies,
        Self::ProxyProtocol,
        Self::ProxyTls,
        Self::RemoteEnabled,
        Self::Listen,
        Self::Domains,
        Self::PublicIp,
        Self::AcmeEnv,
        Self::AcmeEmail,
        Self::NoIpCert,
        Self::NoHttpRedirect,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mode => "Modes",
            Self::LocalEnabled => "Local mode",
            Self::LocalAddr => "Local addr",
            Self::ProxyEnabled => "Proxy mode",
            Self::ProxyAddr => "Proxy addr",
            Self::TrustedProxies => "Authorized IPs",
            Self::ProxyProtocol => "PROXY proto",
            Self::ProxyTls => "Proxy TLS",
            Self::RemoteEnabled => "Remote mode",
            Self::Listen => "HTTPS addr",
            Self::Domains => "Domains",
            Self::PublicIp => "Public IP",
            Self::AcmeEnv => "ACME",
            Self::AcmeEmail => "ACME Email",
            Self::NoIpCert => "IP Cert",
            Self::NoHttpRedirect => "HTTP->HTTPS",
        }
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::LocalAddr
                | Self::ProxyAddr
                | Self::Listen
                | Self::Domains
                | Self::PublicIp
                | Self::AcmeEmail
                | Self::TrustedProxies
        )
    }

    pub fn is_proxy_setting(self) -> bool {
        matches!(
            self,
            Self::ProxyAddr | Self::TrustedProxies | Self::ProxyProtocol | Self::ProxyTls
        )
    }

    pub fn is_remote_setting(self) -> bool {
        matches!(
            self,
            Self::Listen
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
    pub(super) todo_summary: Value,
    pub(super) page: Page,
    pub(super) sel: usize,
    pub(super) scroll: usize,
    pub(super) editing: Option<Field>,
    pub(super) edit_buf: String,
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
            todo_summary: Value::Null,
            page: Page::Local,
            sel: 0,
            scroll: 0,
            editing: None,
            edit_buf: String::new(),
            help_mode: false,
            active_help: None,
            last_rows: 20,
            last_cols: 76,
            notice: None,
        };
        panel.arm_watch();
        panel.refresh();
        panel
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn running(&self) -> bool {
        self.status.running
    }

    pub fn watch_fd(&self) -> RawFd {
        self.watcher.as_ref().map_or(-1, DirWatcher::fd)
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
        self.open = !self.open;
        if self.open {
            self.editing = None;
            self.arm_watch();
            self.refresh();
        }
    }

    pub fn show(&mut self, cwd: Option<&Path>) {
        if let Some(c) = cwd {
            self.project_root = Some(c.to_path_buf());
        }
        self.open = true;
        self.editing = None;
        self.arm_watch();
        self.refresh();
    }

    pub fn hide(&mut self) {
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
        if self.open {
            self.auth_configured = WebAuthConfig::load(&self.store_dir).has_any_auth();
            let snap = manage::read_status_snapshot(&self.store_dir, self.project_root.as_deref());
            self.todo_summary = snap["todo"].clone();
        }
    }

    pub(super) fn field_dimmed(&self, field: Field) -> bool {
        if field == Field::LocalAddr && !self.config.is_local_enabled() {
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
            Field::LocalAddr => self.config.http_only_addr.clone(),
            Field::ProxyEnabled => onoff(self.config.is_proxy_enabled()),
            Field::ProxyAddr => self.config.proxy_addr.clone(),
            Field::TrustedProxies => self.config.trusted_proxies.join(", "),
            Field::ProxyProtocol => onoff(self.config.proxy_protocol),
            Field::ProxyTls => onoff(self.config.proxy_tls),
            Field::RemoteEnabled => onoff(self.config.is_remote_enabled()),
            Field::Listen => self.config.https_addr.clone(),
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
        if let Err(e) = self.config.validate() {
            self.notice = Some(e.clone());
            return WebAction::Notice(e);
        }
        match self.config.save(&self.store_dir) {
            Ok(_) => {
                if restart_if_running && self.status.running {
                    let _ = manage::stop_service(&self.store_dir);
                    if self.config.is_local_enabled()
                        || self.config.is_proxy_enabled()
                        || self.config.is_remote_enabled()
                    {
                        let _ = manage::start_service(&self.store_dir, self.project_root.as_deref(), None);
                    }
                    self.refresh();
                    return WebAction::Notice("Server config applied".into());
                }
                self.refresh();
                WebAction::Notice("Server config saved (restart to apply)".into())
            }
            Err(e) => WebAction::Notice(e),
        }
    }

    pub(super) fn toggle_service(&mut self) -> WebAction {
        if self.status.running {
            match manage::stop_service(&self.store_dir) {
                Ok(_) => {
                    self.refresh();
                    WebAction::Notice("Web server stopped".into())
                }
                Err(e) => WebAction::Notice(e),
            }
        } else {
            match manage::start_service(&self.store_dir, self.project_root.as_deref(), None) {
                Ok(st) => {
                    self.refresh();
                    let url = manage::local_base_url(&st, &self.config);
                    WebAction::Notice(format!("Web server started at {url}"))
                }
                Err(e) => WebAction::Notice(e),
            }
        }
    }

    pub(super) fn restart_service(&mut self) -> WebAction {
        let _ = manage::stop_service(&self.store_dir);
        match manage::start_service(&self.store_dir, self.project_root.as_deref(), None) {
            Ok(st) => {
                self.refresh();
                let url = manage::local_base_url(&st, &self.config);
                WebAction::Notice(format!("Web server restarted at {url}"))
            }
            Err(e) => WebAction::Notice(e),
        }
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
            Err(e) => WebAction::Notice(e),
        }
    }

    pub(super) fn renew_certs(&mut self) -> WebAction {
        match manage::trigger_renew(&self.store_dir) {
            Ok(_) => WebAction::Notice("ACME renewal triggered".into()),
            Err(e) => WebAction::Notice(e),
        }
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}
