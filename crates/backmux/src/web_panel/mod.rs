//! Unified Guided & Advanced Backmux Web & ACME Server window (`A1` #197, `A2` #84, `A3` #198).
//!
//! Exposes `Guided` (`This computer`, `Local network`, `Internet`) and `Advanced`
//! views over the same `WebConfigFile`, separating edited `draft` values from
//! saved `config.json`, post-bind active `status.json` listeners, and client-usable URLs.
mod actions;
mod desktop;
mod edit;
mod guide;
pub mod help_cards;
mod input;
mod render;
mod setup;
mod status_render;
#[cfg(test)]
mod tests;
mod trust;

use crate::events::DirWatcher;
use crate::web::auth::unix_now;
use crate::web::auth_config::WebAuthConfig;
use crate::web::manage;
use crate::web::pairing::{list_paired_devices, load_invite, PairedDevice, PersistedPairingInvite};
use crate::web::state::{detect_stale_status, read_live_status, WebConfigFile, WebStatusFile};
use serde_json::Value;
use std::collections::BTreeSet;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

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
    Guided,
    Advanced,
}

impl Page {
    pub fn next(self) -> Self {
        match self {
            Self::Guided => Self::Advanced,
            Self::Advanced => Self::Guided,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GuidedScope {
    ThisComputer,
    LocalNetwork,
    Internet,
}

impl GuidedScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::ThisComputer => "This computer",
            Self::LocalNetwork => "Local network",
            Self::Internet => "Internet",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::ThisComputer => Self::LocalNetwork,
            Self::LocalNetwork => Self::Internet,
            Self::Internet => Self::ThisComputer,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowItem {
    Field(Field),
    PairedDevice(usize),
    RememberedHost(usize),
}

/// Editable fields shared across Guided and Advanced views.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Mode,
    GuidedScope,
    LocalEnabled,
    Lan,
    LocalAddr,
    LocalPort,
    LanDiscovery,
    AdvertiseName,
    PairDevice,
    ConnectUrl,
    ConnectHost,
    ConnectBrowser,
    ExportLanCa,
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
        Self::LanDiscovery,
        Self::AdvertiseName,
        Self::PairDevice,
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
        Self::ConnectUrl,
        Self::ConnectHost,
        Self::ConnectBrowser,
        Self::ExportLanCa,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ValidationPort => "Validation port",
            Self::PublicPort => "Public HTTPS",
            Self::CertPath => "PEM chain",
            Self::KeyPath => "PEM key path",
            Self::Mode => "View",
            Self::GuidedScope => "Share with",
            Self::Password => "Web password",
            Self::Lan => "LAN HTTPS",
            Self::LocalPort => "Local port",
            Self::LanDiscovery => "LAN discovery",
            Self::AdvertiseName => "Server name",
            Self::PairDevice => "Pair device",
            Self::ConnectUrl => "Host URL",
            Self::ConnectHost => "Connect to host",
            Self::ConnectBrowser => "Open browser",
            Self::ExportLanCa => "Export LAN CA",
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

    pub(super) fn is_port(self) -> bool {
        matches!(self, Self::LocalPort | Self::ProxyPort | Self::HttpsPort)
    }

    pub(super) fn is_endpoint(self) -> bool {
        self.is_port() || matches!(self, Self::LocalAddr | Self::ProxyAddr | Self::Listen)
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::ConnectUrl
                | Self::LocalAddr
                | Self::LocalPort
                | Self::AdvertiseName
                | Self::ProxyPort
                | Self::HttpsPort
                | Self::ProxyAddr
                | Self::Listen
                | Self::ValidationPort
                | Self::PublicPort
                | Self::CertPath
                | Self::KeyPath
                | Self::Domains
                | Self::PublicIp
                | Self::AcmeEmail
                | Self::TrustedProxies
        )
    }

    pub fn is_proxy_setting(self) -> bool {
        matches!(
            self,
            Self::ProxyAddr
                | Self::ProxyPort
                | Self::TrustedProxies
                | Self::ProxyProtocol
                | Self::ProxyTls
        )
    }

    pub fn is_remote_setting(self) -> bool {
        matches!(
            self,
            Self::Listen
                | Self::HttpsPort
                | Self::Certificate
                | Self::ValidationPort
                | Self::PublicPort
                | Self::CertPath
                | Self::KeyPath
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
    pub(super) draft: WebConfigFile,
    pub(super) saved: WebConfigFile,
    pub(super) dirty_draft: bool,
    pub(super) status: WebStatusFile,
    pub(super) stale_status_note: Option<String>,
    pub(super) auth_configured: bool,
    pub(super) lan_pairing_enabled: bool,
    pub(super) paired_devices: Vec<PairedDevice>,
    remembered_hosts: Vec<desktop::RememberedHost>,
    pub(super) connect_url: String,
    pub(super) connect_browser: bool,
    pub(super) recorded_session: bool,
    pub(super) show_trust_card: bool,
    pub(super) active_pair_invite: Option<PersistedPairingInvite>,
    pub(super) active_pair_phrase: Option<Zeroizing<String>>,
    pub(super) hide_pair_phrase: bool,
    pub(super) show_pair_card: bool,
    pub(super) diag_scroll: usize,
    pub(super) last_copied_diag: Option<String>,
    pub(super) last_open_url: Option<String>,
    setup: setup::Setup,
    pub(super) todo_summary: Value,
    pub(super) page: Page,
    pub(super) sel: usize,
    pub(super) scroll: usize,
    pub(super) editing: Option<Field>,
    pub(super) edit_buf: String,
    pub(super) edit_cursor: usize,
    pub(super) in_bracketed_paste: bool,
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
            draft: WebConfigFile::default(),
            saved: WebConfigFile::default(),
            dirty_draft: false,
            status: WebStatusFile::default(),
            stale_status_note: None,
            auth_configured: false,
            lan_pairing_enabled: false,
            paired_devices: Vec::new(),
            remembered_hosts: Vec::new(),
            connect_url: String::new(),
            connect_browser: true,
            recorded_session: std::env::var_os("BACKMUX_ID").is_some(),
            show_trust_card: false,
            active_pair_invite: None,
            active_pair_phrase: None,
            hide_pair_phrase: false,
            show_pair_card: false,
            diag_scroll: 0,
            last_copied_diag: None,
            last_open_url: None,
            setup: setup::Setup::default(),
            todo_summary: Value::Null,
            page: Page::Guided,
            sel: 0,
            scroll: 0,
            editing: None,
            edit_buf: String::new(),
            edit_cursor: 0,
            in_bracketed_paste: false,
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
        self.setup
            .fd()
            .unwrap_or_else(|| self.watcher.as_ref().map_or(-1, DirWatcher::fd))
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
        if self.setup.fd().is_some() {
            return self.finish_job();
        }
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
        self.arm_watch();
        self.refresh();
    }

    pub fn hide(&mut self) {
        self.setup.guide = None;
        self.setup.preview = None;
        self.cancel_edit();
        self.open = false;
        self.help_mode = false;
        self.active_help = None;
    }

    pub fn close_help_card(&mut self) {
        self.active_help = None;
    }

    pub fn has_pending_changes(&self) -> bool {
        self.dirty_draft && self.draft != self.saved
    }

    pub fn guided_scope(&self) -> GuidedScope {
        if self.draft.is_remote_enabled() {
            GuidedScope::Internet
        } else if self.draft.is_local_enabled() && self.draft.lan_addr.is_some() {
            GuidedScope::LocalNetwork
        } else {
            GuidedScope::ThisComputer
        }
    }

    pub(super) fn visible_rows(&self) -> Vec<RowItem> {
        let mut items: Vec<RowItem> = match self.page {
            Page::Guided => match self.guided_scope() {
                GuidedScope::ThisComputer => vec![
                    Field::GuidedScope,
                    Field::LocalAddr,
                    Field::LocalPort,
                    Field::Password,
                    Field::ConnectUrl,
                    Field::ConnectHost,
                    Field::ConnectBrowser,
                ],
                GuidedScope::LocalNetwork => vec![
                    Field::GuidedScope,
                    Field::LocalAddr,
                    Field::LocalPort,
                    Field::LanDiscovery,
                    Field::PairDevice,
                    Field::ExportLanCa,
                    Field::Password,
                    Field::ConnectUrl,
                    Field::ConnectHost,
                    Field::ConnectBrowser,
                ],
                GuidedScope::Internet => vec![
                    Field::GuidedScope,
                    Field::Listen,
                    Field::HttpsPort,
                    Field::Domains,
                    Field::AcmeEnv,
                    Field::Password,
                ],
            },
            Page::Advanced => Field::ADVANCED.to_vec(),
        }
        .into_iter()
        .map(RowItem::Field)
        .collect();

        if self.page == Page::Advanced || self.guided_scope() == GuidedScope::LocalNetwork {
            for (idx, dev) in self.paired_devices.iter().enumerate() {
                if !dev.revoked {
                    items.push(RowItem::PairedDevice(idx));
                }
            }
        }
        for idx in 0..self.remembered_hosts.len() {
            items.push(RowItem::RememberedHost(idx));
        }
        items
    }

    pub fn refresh(&mut self) {
        let disk_cfg = WebConfigFile::load(&self.store_dir);
        if !self.dirty_draft {
            self.draft = disk_cfg.clone();
        } else if self.draft == disk_cfg {
            self.dirty_draft = false;
        }
        self.saved = disk_cfg;
        self.status = read_live_status(&self.store_dir);
        self.stale_status_note = detect_stale_status(&self.store_dir);
        self.paired_devices = list_paired_devices(&self.store_dir);
        self.refresh_remembered_hosts();
        let inv = load_invite(&self.store_dir);
        let invite_open = inv.as_ref().is_some_and(|i| i.is_open(unix_now()));
        if !invite_open {
            self.active_pair_phrase = None;
            self.show_pair_card = false;
        }
        self.active_pair_invite = inv.filter(|_| invite_open);

        if matches!(
            (self.status.running, self.notice.as_deref()),
            (true, Some("Server stopped")) | (false, Some("Server started"))
        ) {
            self.notice = None;
        }
        if self.open {
            self.setup.addresses = crate::web::lan_ca::local_interface_ips(true);
            let auth = WebAuthConfig::load(&self.store_dir);
            self.setup.oidc = auth.oidc_configured();
            self.auth_configured = auth.has_any_auth();
            self.lan_pairing_enabled = auth.lan_pairing_enabled;
            self.setup.password_set = auth.spake2.is_some();
            let snap = manage::read_status_snapshot(&self.store_dir, self.project_root.as_deref());
            self.todo_summary = snap["todo"].clone();
        }
    }

    pub(super) fn field_dimmed(&self, field: Field) -> bool {
        if matches!(
            field,
            Field::LocalAddr | Field::LocalPort | Field::Lan | Field::LanDiscovery
        ) && !self.draft.is_local_enabled()
        {
            return true;
        }
        if field.is_proxy_setting() && !self.draft.is_proxy_enabled() {
            return true;
        }
        if field.is_remote_setting() && !self.draft.is_remote_enabled() {
            return true;
        }
        false
    }
}
