//! Private outbound OpenAI Secure MCP Tunnel configuration, Vault credentials,
//! and separate lifecycle tracking (`running`, `connected`, `discovery`, `last_call`) (#202).
use super::todo_server::TodoMcpRole;
pub use super::tunnel_service::{
    apply_tunnel_config_patch, read_live_tunnel_status, restart_tunnel_service, run_tunnel_cli,
    start_tunnel_service, stop_tunnel_service,
};
pub(crate) use super::tunnel_service::{canonical_store, manager_host, observe};
use crate::api::ExecutionRef;
use crate::vault::Vault;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SERVICE_NAME: &str = "backmux-mcp-tunnel";
pub const TUNNEL_CONFIG_FILE: &str = "mcp_tunnel_config.json";
pub const TUNNEL_STATUS_FILE: &str = "mcp_tunnel_status.json";
pub const DEFAULT_VAULT_SECRET: &str = "openai_mcp_tunnel_token";
pub const DEFAULT_OPENAI_RELAY_URL: &str = "https://api.openai.com";
pub const OPENAI_TUNNEL_SETTINGS_URL: &str =
    "https://platform.openai.com/settings/organization/tunnels";
pub const CHATGPT_PLUGINS_URL: &str = "https://chatgpt.com/plugins";

pub(crate) fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub(crate) fn write_private_json(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let parent = path.parent().ok_or("Missing configuration directory")?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|e| e.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Local M1 target served behind the outbound OpenAI Secure MCP Tunnel.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelTargetMode {
    /// Private M1 `TodoMcpServer` stdio child (works with `backmux web` stopped / inbound sharing disabled).
    #[default]
    Stdio,
    /// Loopback HTTP `POST /mcp/todo` against a local `backmux web` listener.
    Http,
}

impl TunnelTargetMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "stdio" => Ok(Self::Stdio),
            "http" | "loopback" => Ok(Self::Http),
            other => Err(format!(
                "Unknown tunnel target mode '{other}' (expected stdio or http)."
            )),
        }
    }
}

/// Persisted non-secret tunnel settings (`<store>/web/mcp_tunnel_config.json`, `0600`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelConfigFile {
    pub relay_url: String,
    pub tunnel_name: String,
    pub tunnel_id: String,
    pub client_path: String,
    /// Vault key name storing the encrypted tunnel token (`<store>/vault`, `0600`).
    pub vault_secret: String,
    pub target_mode: TunnelTargetMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_http_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub role: TodoMcpRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub openai_project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ca_cert_path: Option<String>,
}

impl Default for TunnelConfigFile {
    fn default() -> Self {
        Self {
            relay_url: DEFAULT_OPENAI_RELAY_URL.into(),
            tunnel_name: "backmux-todo".into(),
            tunnel_id: String::new(),
            client_path: "tunnel-client".into(),
            vault_secret: DEFAULT_VAULT_SECRET.into(),
            target_mode: TunnelTargetMode::Stdio,
            local_http_url: None,
            project: None,
            role: TodoMcpRole::Operator,
            organization_id: None,
            openai_project_id: None,
            ca_cert_path: None,
        }
    }
}

impl TunnelConfigFile {
    pub fn path(store_dir: &Path) -> PathBuf {
        store_dir.join("web").join(TUNNEL_CONFIG_FILE)
    }

    pub fn load(store_dir: &Path) -> Self {
        fs::read(Self::path(store_dir))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn validate(&self) -> Result<(), String> {
        validate_endpoint(&self.relay_url, false)?;
        if reqwest::Url::parse(&self.relay_url).is_ok_and(|url| url.path() != "/") {
            return Err(
                "The control-plane base URL must be a host root without an API path.".into(),
            );
        }
        if self.tunnel_name.trim().is_empty() || self.client_path.trim().is_empty() {
            return Err("Tunnel name and client executable cannot be empty.".into());
        }
        if !self.tunnel_id.is_empty() && !valid_tunnel_id(&self.tunnel_id) {
            return Err(
                "Invalid OpenAI tunnel ID; copy the complete tunnel ID from Platform settings."
                    .into(),
            );
        }
        if self.vault_secret.trim().is_empty() {
            return Err("Vault secret name cannot be empty.".into());
        }
        if let Some(url) = &self.local_http_url {
            validate_endpoint(url, true)?;
        }
        Ok(())
    }

    pub fn save(&self, store_dir: &Path) -> Result<PathBuf, String> {
        self.validate()?;
        let p = Self::path(store_dir);
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        write_private_json(&p, &bytes)?;
        Ok(p)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelRunningState {
    pub active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution: Option<ExecutionRef>,
    pub target_mode: TunnelTargetMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_unix: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelConnectedState {
    pub active: bool,
    pub relay_url: String,
    pub tunnel_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connected_unix: Option<i64>,
    pub reconnect_count: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelDiscoveryState {
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_name: Option<String>,
    pub tool_count: usize,
    pub tools: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_unix: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelLastCallState {
    pub completed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

/// Diagnostic classification distinguishing external OpenAI account/workspace
/// permission errors from local Backmux unreachability (#202).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TunnelDiagCategory {
    #[default]
    Stopped,
    Starting,
    Healthy,
    CredentialMissing,
    ClientUnavailable,
    ExternalAccountOrWorkspacePermission,
    LocalBackmuxUnreachable,
    RelayNetworkError,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelDiagnostics {
    pub category: TunnelDiagCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub http_status: Option<u16>,
    pub message: String,
    pub updated_unix: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TunnelSetupLinks {
    pub openai_tunnel_settings_url: String,
    pub chatgpt_plugins_url: String,
    pub vault_secret: String,
    pub credential_present: bool,
    pub setup_steps: Vec<String>,
}

impl TunnelSetupLinks {
    pub fn for_store(store_dir: &Path, cfg: &TunnelConfigFile) -> Self {
        Self {
            openai_tunnel_settings_url: OPENAI_TUNNEL_SETTINGS_URL.into(),
            chatgpt_plugins_url: CHATGPT_PLUGINS_URL.into(),
            vault_secret: cfg.vault_secret.clone(),
            credential_present: has_tunnel_secret(store_dir, &cfg.vault_secret),
            setup_steps: vec![
                format!("1. Install the official OpenAI tunnel-client and select a workspace-associated tunnel at {OPENAI_TUNNEL_SETTINGS_URL}."),
                format!("2. Configure the tunnel ID and save its runtime API key in Backmux Vault ('{}') and start backmux-mcp-tunnel.", cfg.vault_secret),
                format!("3. Open {CHATGPT_PLUGINS_URL} -> Add custom MCP server -> Tunnel and select '{}'.", cfg.tunnel_id),
            ],
        }
    }
}

/// Live runtime status (`<store>/web/mcp_tunnel_status.json`, `0600`).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TunnelStatusFile {
    pub running: TunnelRunningState,
    pub connected: TunnelConnectedState,
    pub discovery: TunnelDiscoveryState,
    pub last_call: TunnelLastCallState,
    pub diagnostics: TunnelDiagnostics,
    pub links: TunnelSetupLinks,
    pub updated_unix: i64,
}

impl Default for TunnelStatusFile {
    fn default() -> Self {
        let cfg = TunnelConfigFile::default();
        Self {
            running: TunnelRunningState::default(),
            connected: TunnelConnectedState {
                active: false,
                relay_url: cfg.relay_url.clone(),
                tunnel_name: cfg.tunnel_name.clone(),
                connected_unix: None,
                reconnect_count: 0,
            },
            discovery: TunnelDiscoveryState::default(),
            last_call: TunnelLastCallState::default(),
            diagnostics: TunnelDiagnostics {
                category: TunnelDiagCategory::Stopped,
                http_status: None,
                message: "Tunnel stopped.".into(),
                updated_unix: 0,
            },
            links: TunnelSetupLinks {
                openai_tunnel_settings_url: OPENAI_TUNNEL_SETTINGS_URL.into(),
                chatgpt_plugins_url: CHATGPT_PLUGINS_URL.into(),
                vault_secret: cfg.vault_secret,
                credential_present: false,
                setup_steps: Vec::new(),
            },
            updated_unix: 0,
        }
    }
}

impl TunnelStatusFile {
    pub fn path(store_dir: &Path) -> PathBuf {
        store_dir.join("web").join(TUNNEL_STATUS_FILE)
    }

    pub fn save(&self, store_dir: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        write_private_json(&Self::path(store_dir), &bytes)
    }
}

/// Store the runtime tunnel credential inside `<store>/vault` (`0600` encrypted `BMV1`).
pub fn store_tunnel_secret(store_dir: &Path, secret_name: &str, token: &str) -> Result<(), String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err("Tunnel token cannot be empty.".into());
    }
    let mut vault = Vault::open(store_dir.join("vault")).map_err(|e| e.to_string())?;
    vault
        .set(secret_name.trim(), trimmed)
        .map_err(|e| e.to_string())
}

pub fn has_tunnel_secret(store_dir: &Path, secret_name: &str) -> bool {
    Vault::open(store_dir.join("vault"))
        .ok()
        .and_then(|v| v.get(secret_name.trim()).map(|s| !s.trim().is_empty()))
        .unwrap_or(false)
}

/// Parse authorities before checking locality; prefix matching accepts attacker-controlled hosts.
pub(crate) fn validate_endpoint(raw: &str, loopback_only: bool) -> Result<(), String> {
    let url = reqwest::Url::parse(raw).map_err(|_| "Invalid tunnel HTTP(S) URL.")?;
    let loopback = match url.host_str() {
        Some("localhost" | "[::1]" | "::1") => true,
        Some(host) => host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (loopback_only && !loopback)
        || !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
    {
        return Err("Use HTTPS (HTTP is allowed only on loopback), without credentials, query, or fragment.".into());
    }
    Ok(())
}

fn valid_tunnel_id(id: &str) -> bool {
    let Some(tail) = id.strip_prefix("tunnel_") else {
        return false;
    };
    let valid = |s: &str, len| {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    valid(tail, 32)
        || tail
            .split_once('_')
            .is_some_and(|(ns, value)| valid(ns, 4) && valid(value, 32))
}
