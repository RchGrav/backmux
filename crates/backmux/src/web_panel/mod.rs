//! Native floating Backmux Web & ACME Server window state and zero-polling watcher.
mod input;
mod render;

use crate::events::DirWatcher;
use crate::web::manage;
use crate::web::state::{read_live_status, WebConfigFile, WebMode, WebStatusFile};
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

/// Editable fields in the Server panel list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Mode,
    Listen,
    Domains,
    PublicIp,
    AcmeEnv,
    AcmeEmail,
    TrustedProxies,
    NoIpCert,
    ProxyProtocol,
    NoHttpRedirect,
}

impl Field {
    pub const ALL: [Self; 10] = [
        Self::Mode,
        Self::Listen,
        Self::Domains,
        Self::PublicIp,
        Self::AcmeEnv,
        Self::AcmeEmail,
        Self::TrustedProxies,
        Self::NoIpCert,
        Self::ProxyProtocol,
        Self::NoHttpRedirect,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mode => "Mode",
            Self::Listen => "Listen",
            Self::Domains => "Domains",
            Self::PublicIp => "Public IP",
            Self::AcmeEnv => "ACME",
            Self::AcmeEmail => "ACME Email",
            Self::TrustedProxies => "Proxies",
            Self::NoIpCert => "IP Cert",
            Self::ProxyProtocol => "PROXY Proto",
            Self::NoHttpRedirect => "HTTP->HTTPS",
        }
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::Listen | Self::Domains | Self::PublicIp | Self::AcmeEmail | Self::TrustedProxies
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
    pub(super) todo_summary: Value,
    pub(super) sel: usize,
    pub(super) editing: Option<Field>,
    pub(super) edit_buf: String,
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
            todo_summary: Value::Null,
            sel: 0,
            editing: None,
            edit_buf: String::new(),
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
    }

    pub fn refresh(&mut self) {
        self.config = WebConfigFile::load(&self.store_dir);
        self.status = read_live_status(&self.store_dir);
        let snap = manage::read_status_snapshot(&self.store_dir, self.project_root.as_deref());
        self.todo_summary = snap["todo"].clone();
    }

    pub(super) fn field_value(&self, field: Field) -> String {
        match field {
            Field::Mode => self.config.mode.as_str().into(),
            Field::Listen => match self.config.mode {
                WebMode::HttpOnly => self.config.http_only_addr.clone(),
                WebMode::Edge | WebMode::ReverseProxy => self.config.https_addr.clone(),
            },
            Field::Domains => self.config.domains.join(", "),
            Field::PublicIp => self.config.public_ip.clone().unwrap_or_default(),
            Field::AcmeEnv => if self.config.acme_production {
                "production".into()
            } else {
                "staging".into()
            },
            Field::AcmeEmail => self.config.acme_email.clone().unwrap_or_default(),
            Field::TrustedProxies => self.config.trusted_proxies.join(", "),
            Field::NoIpCert => if self.config.no_ip_cert { "off" } else { "on" }.into(),
            Field::ProxyProtocol => if self.config.proxy_protocol { "on" } else { "off" }.into(),
            Field::NoHttpRedirect => if self.config.no_http_redirect { "off" } else { "on" }.into(),
        }
    }

    pub(super) fn save_config(&mut self) -> WebAction {
        if let Err(e) = self.config.validate() {
            return WebAction::Notice(e);
        }
        match self.config.save(&self.store_dir) {
            Ok(_) => {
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
