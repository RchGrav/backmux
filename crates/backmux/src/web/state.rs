//! Persisted configuration and live status snapshots for `backmux web` and ACME.
//!
//! Files live under `<store_dir>/web/` with mode `0600` (`config.json`, `status.json`)
//! and NEVER store secret token contents — only filesystem paths.
use super::acme::write_atomic_private;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const CONFIG_FILE: &str = "config.json";
pub const STATUS_FILE: &str = "status.json";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WebMode {
    #[default]
    HttpOnly,
    Edge,
    ReverseProxy,
}

impl WebMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HttpOnly => "http-only",
            Self::Edge => "edge",
            Self::ReverseProxy => "reverse-proxy",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::HttpOnly => Self::Edge,
            Self::Edge => Self::ReverseProxy,
            Self::ReverseProxy => Self::HttpOnly,
        }
    }
}

fn default_true() -> bool {
    true
}

/// Persisted settings for managed `backmux web` launches (`<store_dir>/web/config.json`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfigFile {
    pub mode: WebMode,
    pub local_enabled: Option<bool>,
    pub proxy_enabled: Option<bool>,
    pub remote_enabled: Option<bool>,
    pub http_only_addr: String,
    /// When selected in the Server panel, serve Local over LAN HTTPS instead of HTTP.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_addr: Option<std::net::SocketAddr>,
    #[serde(default = "default_true")]
    pub lan_discovery: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advertise_name: Option<String>,
    pub proxy_addr: String,
    pub proxy_tls: bool,
    pub http_addr: String,
    pub https_addr: String,
    pub external_https_port: Option<u16>,
    pub no_http_redirect: bool,
    pub domains: Vec<String>,
    pub public_ip: Option<String>,
    pub no_ip_cert: bool,
    pub acme_production: bool,
    pub acme_directory: Option<String>,
    pub acme_ca_cert: Option<String>,
    pub acme_email: Option<String>,
    pub proxy_protocol: bool,
    pub trusted_proxies: Vec<String>,
    pub tls_cert: Option<String>,
    pub tls_key: Option<String>,
    pub self_signed: bool,
}

impl Default for WebConfigFile {
    fn default() -> Self {
        Self {
            mode: WebMode::HttpOnly,
            local_enabled: Some(true),
            proxy_enabled: Some(false),
            remote_enabled: Some(false),
            http_only_addr: "127.0.0.1:8787".into(),
            lan_addr: None,
            lan_discovery: true,
            advertise_name: None,
            proxy_addr: "127.0.0.1:8788".into(),
            proxy_tls: false,
            http_addr: "0.0.0.0:80".into(),
            https_addr: "0.0.0.0:443".into(),
            external_https_port: None,
            no_http_redirect: false,
            domains: Vec::new(),
            public_ip: None,
            no_ip_cert: false,
            acme_production: false,
            acme_directory: None,
            acme_ca_cert: None,
            acme_email: None,
            proxy_protocol: false,
            trusted_proxies: Vec::new(),
            tls_cert: None,
            tls_key: None,
            self_signed: false,
        }
    }
}

impl WebConfigFile {
    pub fn is_local_enabled(&self) -> bool {
        self.local_enabled.unwrap_or(self.mode == WebMode::HttpOnly)
    }

    pub fn is_proxy_enabled(&self) -> bool {
        self.proxy_enabled
            .unwrap_or(self.mode == WebMode::ReverseProxy)
    }

    pub fn is_remote_enabled(&self) -> bool {
        self.remote_enabled.unwrap_or(self.mode == WebMode::Edge)
    }

    pub fn sync_legacy_mode(&mut self) {
        if self.is_remote_enabled() {
            self.mode = WebMode::Edge;
        } else if self.is_proxy_enabled() {
            self.mode = WebMode::ReverseProxy;
        } else {
            self.mode = WebMode::HttpOnly;
        }
    }

    pub fn path(store_dir: &Path) -> PathBuf {
        store_dir.join("web").join(CONFIG_FILE)
    }

    pub fn load(store_dir: &Path) -> Self {
        let p = Self::path(store_dir);
        std::fs::read(&p)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, store_dir: &Path) -> Result<PathBuf, String> {
        let p = Self::path(store_dir);
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| format!("Failed to serialize web config: {e}"))?;
        write_atomic_private(&p, &bytes)?;
        Ok(p)
    }

    /// Convert persisted settings into `backmux web` CLI arguments.
    /// Unchecked modes emit no listener flags and have zero runtime effect.
    pub fn to_cli_args(&self, project_root: Option<&Path>) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(root) = project_root {
            args.push("--project".into());
            args.push(root.display().to_string());
        }
        let local = self.is_local_enabled();
        let proxy = self.is_proxy_enabled();
        let remote = self.is_remote_enabled();

        let append_discovery = |args: &mut Vec<String>| {
            if !self.lan_discovery {
                args.push("--no-lan-discovery".into());
            }
            if let Some(name) = self
                .advertise_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                args.push("--advertise-name".into());
                args.push(name.to_string());
            }
        };

        if let Some(addr) = self.lan_addr.filter(|_| local && !proxy && !remote) {
            args.extend([
                "--https-addr".into(),
                addr.to_string(),
                "--self-signed".into(),
            ]);
            append_discovery(&mut args);
            return args;
        }
        if local && !proxy && !remote {
            args.push("--http-only".into());
            args.push(self.http_only_addr.clone());
        } else {
            if let Some(addr) = self.lan_addr.filter(|_| local && !remote) {
                args.extend([
                    "--remote-enabled".into(),
                    "--https-addr".into(),
                    addr.to_string(),
                    "--self-signed".into(),
                ]);
            } else if local {
                args.push("--local-http".into());
                args.push(self.http_only_addr.clone());
            }
            if proxy {
                let flag = if self.proxy_tls {
                    "--proxy-https"
                } else {
                    "--proxy-http"
                };
                args.push(flag.into());
                args.push(self.proxy_addr.clone());
                if self.proxy_protocol {
                    args.push("--proxy-protocol".into());
                }
                for p in &self.trusted_proxies {
                    let s = p.trim();
                    if !s.is_empty() {
                        args.push("--trusted-proxy".into());
                        args.push(s.to_string());
                    }
                }
            }
            if remote {
                args.push("--remote-enabled".into());
                args.push("--http-addr".into());
                args.push(self.http_addr.clone());
                args.push("--https-addr".into());
                args.push(self.https_addr.clone());
            }
        }
        if remote || (proxy && self.proxy_tls) {
            if let Some(port) = self.external_https_port {
                args.push("--external-https-port".into());
                args.push(port.to_string());
            }
            if self.no_http_redirect {
                args.push("--no-http-redirect".into());
            }
            if let Some(dir) = self
                .acme_directory
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                args.push("--acme-dir".into());
                args.push(dir.trim().to_string());
            } else if self.acme_production {
                args.push("--acme-production".into());
            } else {
                args.push("--acme-staging".into());
            }
            if let Some(ca) = self
                .acme_ca_cert
                .as_deref()
                .filter(|s| !s.trim().is_empty())
            {
                args.push("--acme-ca-cert".into());
                args.push(ca.trim().to_string());
            }
            if let Some(email) = self.acme_email.as_deref().filter(|s| !s.trim().is_empty()) {
                args.push("--acme-email".into());
                args.push(email.trim().to_string());
            }
            for d in &self.domains {
                let s = d.trim();
                if !s.is_empty() {
                    args.push("--domain".into());
                    args.push(s.to_string());
                }
            }
            if let Some(ip) = self.public_ip.as_deref().filter(|s| !s.trim().is_empty()) {
                args.push("--public-ip".into());
                args.push(ip.trim().to_string());
            }
            if self.no_ip_cert {
                args.push("--no-ip-cert".into());
            }
            if let Some(crt) = &self.tls_cert {
                args.extend(["--tls-cert".into(), crt.clone()]);
            }
            if let Some(key) = &self.tls_key {
                args.extend(["--tls-key".into(), key.clone()]);
            }
            if self.tls_cert.is_none() && self.tls_key.is_none() && self.self_signed {
                args.push("--self-signed".into());
            }
        }
        append_discovery(&mut args);
        args
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.is_local_enabled() && self.lan_addr.is_some() && self.is_remote_enabled() {
            return Err("LAN HTTPS and Remote Internet HTTPS both use the direct HTTPS listener. Disable one or switch Local to 127.0.0.1 HTTP.".into());
        }
        self.http_only_addr
            .parse::<std::net::SocketAddr>()
            .map_err(|e| format!("Invalid local address: {e}"))?;
        self.proxy_addr
            .parse::<std::net::SocketAddr>()
            .map_err(|e| format!("Invalid proxy address: {e}"))?;
        self.http_addr
            .parse::<std::net::SocketAddr>()
            .map_err(|e| format!("Invalid http_addr: {e}"))?;
        self.https_addr
            .parse::<std::net::SocketAddr>()
            .map_err(|e| format!("Invalid https_addr: {e}"))?;
        if let Some(ip) = self.public_ip.as_deref().filter(|s| !s.trim().is_empty()) {
            ip.trim()
                .parse::<IpAddr>()
                .map_err(|e| format!("Invalid public_ip: {e}"))?;
        }
        for p in &self.trusted_proxies {
            p.trim()
                .parse::<IpAddr>()
                .map_err(|e| format!("Invalid authorized proxy IP '{p}': {e}"))?;
        }
        if self.is_proxy_enabled() && self.trusted_proxies.iter().all(|s| s.trim().is_empty()) {
            return Err("Proxy mode requires at least one Authorized proxy IP.".into());
        }
        if self.is_proxy_enabled() && self.proxy_protocol && self.trusted_proxies.is_empty() {
            return Err("PROXY protocol requires at least one Authorized proxy IP.".into());
        }
        Ok(())
    }
}

/// Certificate status for either the shortlived IP slot or the FQDN slot.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CertSlotStatus {
    pub enabled: bool,
    pub subjects: Vec<String>,
    pub not_after_unix: Option<i64>,
    pub remaining_secs: Option<u64>,
    pub ari_window_start_unix: Option<i64>,
    pub ari_window_end_unix: Option<i64>,
    pub last_error: Option<String>,
    pub next_check_unix: Option<i64>,
    pub last_result: Option<String>,
    pub last_attempt_unix: Option<i64>,
}

/// Persisted live runtime status (`<store_dir>/web/status.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebStatusFile {
    /// Immutable settings consumed by this managed launch, independent of later saved edits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_config: Option<WebConfigFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<crate::api::ExecutionRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_dev: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_ino: Option<u64>,
    pub pid: Option<u32>,
    pub running: bool,
    pub mode: WebMode,
    pub tls: bool,
    pub uses_lan_ca: bool,
    pub local_http_addr: Option<String>,
    pub proxy_http_addr: Option<String>,
    pub proxy_https_addr: Option<String>,
    pub http_addr: Option<String>,
    pub https_addr: Option<String>,
    pub local_url: Option<String>,
    pub public_url: Option<String>,
    pub domains: Vec<String>,
    pub public_ip: Option<String>,
    pub acme_production: bool,
    pub acme_directory: String,
    pub operator_token_path: Option<String>,
    pub viewer_token_path: Option<String>,
    pub ip_cert: CertSlotStatus,
    pub fqdn_cert: CertSlotStatus,
    pub updated_unix: i64,
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn status_path(store_dir: &Path) -> PathBuf {
    store_dir.join("web").join(STATUS_FILE)
}

pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return false;
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// Listener metadata belongs to a single execution. Only foreground and
/// legacy servers lack a manager record and use PID liveness alone.
pub fn read_live_status(store_dir: &Path) -> WebStatusFile {
    let mut status = published_status(store_dir);
    if status.running && status.execution.is_some() {
        status.running = super::service::is_current(store_dir, &status).unwrap_or(false);
    }
    status
}

/// Detect when `<store_dir>/web/status.json` still says `running: true` on disk
/// for an exited PID or a replaced Backmux execution (`#84` stale status check).
pub fn detect_stale_status(store_dir: &Path) -> Option<String> {
    let raw: WebStatusFile = std::fs::read(status_path(store_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())?;
    if !raw.running {
        return None;
    }
    let pid = raw.pid.unwrap_or(0);
    if !raw.pid.is_some_and(pid_alive) {
        return Some(format!(
            "Stale status file on disk from exited PID {pid} (ignored; server is stopped)."
        ));
    }
    if raw.execution.is_some() && !super::service::is_current(store_dir, &raw).unwrap_or(false) {
        return Some(format!(
            "Stale status file on disk from previous execution PID {pid} (ignored; no matching active listener is published)."
        ));
    }
    None
}

pub(super) fn published_status(store_dir: &Path) -> WebStatusFile {
    let path = status_path(store_dir);
    let mut st: WebStatusFile = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if st.running && !st.pid.is_some_and(pid_alive) {
        st.running = false;
    }
    let now = now_unix();
    for slot in [&mut st.ip_cert, &mut st.fqdn_cert] {
        if let Some(exp) = slot.not_after_unix {
            slot.remaining_secs = Some(exp.saturating_sub(now).max(0) as u64);
        }
    }
    st
}

/// Thread-safe status tracker persisted atomically to `<store_dir>/web/status.json`.
pub struct StatusTracker {
    path: PathBuf,
    inner: RwLock<WebStatusFile>,
}

impl StatusTracker {
    pub fn new(store_dir: &Path, initial: WebStatusFile) -> Arc<Self> {
        Arc::new(Self {
            path: status_path(store_dir),
            inner: RwLock::new(initial),
        })
    }

    pub fn snapshot(&self) -> WebStatusFile {
        let mut st = self.inner.read().unwrap_or_else(|p| p.into_inner()).clone();
        let now = now_unix();
        for slot in [&mut st.ip_cert, &mut st.fqdn_cert] {
            if let Some(exp) = slot.not_after_unix {
                slot.remaining_secs = Some(exp.saturating_sub(now).max(0) as u64);
            }
        }
        st
    }

    pub fn update(&self, f: impl FnOnce(&mut WebStatusFile)) {
        // Keep publication ordered. Otherwise one slot can rename its older
        // snapshot over a newer renewal result from the other slot.
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        f(&mut guard);
        guard.updated_unix = now_unix();
        if let Ok(bytes) = serde_json::to_vec_pretty(&*guard) {
            let _ = write_atomic_private(&self.path, &bytes);
        }
    }

    pub fn update_cert(&self, slot: &str, f: impl FnOnce(&mut CertSlotStatus)) {
        self.update(|st| {
            if slot == "ip" {
                f(&mut st.ip_cert);
            } else {
                f(&mut st.fqdn_cert);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn stale_status_rejects_dead_pid_and_unmatched_managed_execution() {
        let dir = tempfile::tempdir().unwrap();
        let mut status = WebStatusFile {
            running: true,
            pid: Some(u32::MAX),
            ..Default::default()
        };
        let tracker = StatusTracker::new(dir.path(), status.clone());
        tracker.update(|_| {});
        assert!(!read_live_status(dir.path()).running);
        assert!(detect_stale_status(dir.path())
            .unwrap()
            .contains("exited PID"));
        status.pid = Some(std::process::id());
        status.execution = Some(crate::api::ExecutionRef {
            process: crate::api::ProcessRef::try_from("1".repeat(12)).unwrap(),
            store: crate::api::StoreRef::try_from("2".repeat(16)).unwrap(),
            id: crate::api::ExecutionId::try_from("3".repeat(32)).unwrap(),
        });
        tracker.update(|s| *s = status);
        assert!(!read_live_status(dir.path()).running);
        assert!(detect_stale_status(dir.path())
            .unwrap()
            .contains("previous execution"));
    }

    #[test]
    fn persists_private_config_and_status_without_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = WebConfigFile {
            mode: WebMode::ReverseProxy,
            local_enabled: Some(true),
            proxy_enabled: Some(true),
            remote_enabled: Some(false),
            domains: vec!["todo.example.com".into()],
            proxy_protocol: true,
            trusted_proxies: vec!["127.0.0.1".into()],
            ..Default::default()
        };
        cfg.validate().unwrap();
        let cfg_path = cfg.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let loaded = WebConfigFile::load(dir.path());
        assert_eq!(loaded.mode, WebMode::ReverseProxy);
        assert_eq!(loaded.domains, vec!["todo.example.com"]);
        let args = loaded.to_cli_args(None);
        assert!(args.contains(&"--proxy-protocol".to_string()));
        assert!(args.contains(&"--local-http".to_string()));
        assert!(args.contains(&"--proxy-http".to_string()));
        assert!(args.contains(&"--trusted-proxy".to_string()));

        let tracker = StatusTracker::new(
            dir.path(),
            WebStatusFile {
                pid: Some(u32::MAX - 1),
                running: true,
                operator_token_path: Some("/tmp/operator.token".into()),
                ..Default::default()
            },
        );
        tracker.update(|_| {});
        let st_path = status_path(dir.path());
        assert_eq!(
            std::fs::metadata(&st_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let text = std::fs::read_to_string(&st_path).unwrap();
        assert!(!text.contains("operator_token="));
        assert!(!read_live_status(dir.path()).running);
    }
}
