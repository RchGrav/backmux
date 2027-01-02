//! Token authentication, session cookies, scoped loopback bootstrap, CSRF/Origin checks,
//! and role-scoped API hosts.
use super::acme::write_atomic_private;
pub use super::auth_guards::{
    can_auto_bootstrap_loopback, check_same_origin, extract_bearer, extract_cookie,
    extract_host_only, is_agent_approval_blocked, is_step_up_action, is_valid_loopback_host,
};
use crate::api::{self, CallerScope};
use crate::vault::Vault;
use axum::http::HeaderMap;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const SESSION_COOKIE: &str = "backmux_todo_session";
pub const CSRF_HEADER: &str = "x-backmux-csrf";
pub const AGENT_HEADER: &str = "x-backmux-agent";
pub(crate) const SESSION_TTL_SECS: u64 = 30 * 24 * 3600;
pub(crate) const SESSION_TTL: Duration = Duration::from_secs(SESSION_TTL_SECS);
const PENDING_2FA_TTL_SECS: u64 = 120;
const SESSION_SLIDE_SECS: u64 = 3600;
const EXCHANGE_TTL: Duration = Duration::from_secs(300);
const MAX_SESSIONS: usize = 256;
const MAX_MCP_KEYS: usize = 256;

/// Access role granted to a browser or WebSocket client.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Operator,
    Viewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::Viewer => "viewer",
        }
    }
}

/// Trust provenance of an authenticated session cookie or bearer call.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthOrigin {
    #[default]
    VerifiedOperator,
    PairedDevice,
    LoopbackAuto,
    TokenBearer,
    PendingWebAuthn2fa,
}

impl AuthOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VerifiedOperator => "verified-operator",
            Self::PairedDevice => "paired-device",
            Self::LoopbackAuto => "loopback-auto",
            Self::TokenBearer => "token-bearer",
            Self::PendingWebAuthn2fa => "pending-2fa",
        }
    }
}

/// Strictly read-only actions permitted for viewer sessions.
pub const VIEWER_ALLOWED_ACTIONS: &[&str] = &[
    "project.current",
    "project.list",
    "persona.leaderboard",
    "persona.dossier",
    "todo.status",
    "todo.list",
    "todo.show",
    "todo.runs",
    "todo.preview",
    "todo.replay",
    "todo.skills",
    "todo.asset",
    "console.search",
    "issue.list",
    "issue.show",
    "task.activity",
    "agent.list",
    "agent.status",
    "agent.history",
    "agent.events",
    "agent.changes",
    "history.list",
    "history.search",
    "history.read",
    "history.context",
    "recording.reconstruct",
    "recording.screenshot",
    "recording.search.open",
    "recording.search.edit",
    "recording.search.read",
    "recording.search.close",
    "chat.peers",
    "chat.history",
    "process.list",
    "remote.list",
];

pub fn action_allowed(role: Role, action: &str) -> bool {
    match role {
        Role::Operator => matches!(
            action,
            "project.current"
                | "project.list"
                | "project.add"
                | "persona.leaderboard"
                | "persona.dossier"
                | "persona.set_role"
                | "persona.retire"
                | "persona.consolidate"
                | "persona.whammy"
                | "persona.rename"
                | "persona.workspace"
                | "persona.note_self"
                | "todo.review"
                | "todo.status"
                | "todo.list"
                | "todo.show"
                | "todo.create"
                | "todo.update"
                | "todo.runs"
                | "todo.preview"
                | "todo.replay"
                | "todo.skills"
                | "todo.asset"
                | "todo.init"
                | "todo.deploy"
                | "todo.run"
                | "todo.stop"
                | "todo.export"
                | "todo.import"
                | "todo.sync"
                | "console.search"
                | "issue.list"
                | "issue.show"
                | "issue.create"
                | "issue.update"
                | "task.activity"
                | "agent.list"
                | "agent.harnesses"
                | "agent.status"
                | "agent.history"
                | "agent.events"
                | "agent.changes"
                | "agent.steer"
                | "agent.cancel"
                | "agent.options"
                | "message.send"
                | "message.received"
                | "message.withdraw"
                | "chat.peers"
                | "chat.history"
                | "process.list" | "process.end" | "process.stop" | "process.kill" | "process.rename"
                | "remote.list"
                | "history.list"
                | "history.search"
                | "history.read"
                | "history.context"
                | "operation.read"
                | "operation.cancel"
                | "recording.reconstruct"
                | "recording.screenshot"
                | "recording.search.open"
                | "recording.search.edit"
                | "recording.search.read"
                | "recording.search.close"
        ),
        Role::Viewer => VIEWER_ALLOWED_ACTIONS.contains(&action),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedSession {
    role: Role,
    expires_unix: u64,
    #[serde(default)]
    origin: AuthOrigin,
    #[serde(default)]
    csrf: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device_id: Option<String>,
}

struct ExchangeEntry {
    role: Role,
    expires_at: Instant,
}

struct McpKeyEntry {
    session_id: String,
    role: Role,
    expires_at: Instant,
}

/// Manages operator/viewer tokens, hashed MCP session keys, and persistent HTTP session cookies.
pub struct AuthStore {
    store_dir: Option<PathBuf>,
    operator_hash: [u8; 32],
    viewer_hash: Option<[u8; 32]>,
    sessions: Mutex<HashMap<[u8; 32], PersistedSession>>,
    sessions_path: Option<PathBuf>,
    codes: Mutex<HashMap<String, ExchangeEntry>>,
    mcp_keys: Mutex<HashMap<[u8; 32], McpKeyEntry>>,
    pub operator_token_path: Option<PathBuf>,
    pub viewer_token_path: Option<PathBuf>,
}

pub type AuthLoadResult = Result<(Arc<AuthStore>, Option<String>, Option<String>), String>;

impl AuthStore {
    pub fn load_or_create(
        store_dir: &Path,
        operator_secret_name: Option<&str>,
        viewer_secret_name: Option<&str>,
    ) -> AuthLoadResult {
        let web_dir = store_dir.join("web");
        std::fs::create_dir_all(&web_dir)
            .map_err(|e| format!("Failed to create {}: {e}", web_dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&web_dir, std::fs::Permissions::from_mode(0o700));
        }

        let (op_token, op_path) = if let Some(name) = operator_secret_name {
            (read_vault_secret(store_dir, name)?, None)
        } else {
            let path = web_dir.join("operator.token");
            (load_or_gen_token(&path)?, Some(path))
        };

        let (viewer_token, viewer_path) = if let Some(name) = viewer_secret_name {
            (Some(read_vault_secret(store_dir, name)?), None)
        } else {
            let path = web_dir.join("viewer.token");
            (Some(load_or_gen_token(&path)?), Some(path))
        };

        let sessions_path = web_dir.join("sessions.json");
        let sessions = load_sessions(&sessions_path, unix_now());
        let store = Arc::new(Self {
            store_dir: Some(store_dir.to_path_buf()),
            operator_hash: sha256_bytes(op_token.as_bytes()),
            viewer_hash: viewer_token.as_deref().map(|t| sha256_bytes(t.as_bytes())),
            sessions: Mutex::new(sessions),
            sessions_path: Some(sessions_path),
            codes: Mutex::new(HashMap::new()),
            mcp_keys: Mutex::new(HashMap::new()),
            operator_token_path: op_path,
            viewer_token_path: viewer_path,
        });
        Ok((store, Some(op_token), viewer_token))
    }

    pub fn verify_token(&self, candidate: &str) -> Option<Role> {
        let digest = sha256_bytes(candidate.trim().as_bytes());
        if ct_eq(&digest, &self.operator_hash) {
            return Some(Role::Operator);
        }
        if let Some(vh) = &self.viewer_hash {
            if ct_eq(&digest, vh) {
                return Some(Role::Viewer);
            }
        }
        None
    }

    pub fn create_exchange_code(&self, role: Role) -> String {
        let code = random_hex_32();
        let mut map = self.codes.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        map.insert(
            code.clone(),
            ExchangeEntry {
                role,
                expires_at: now + EXCHANGE_TTL,
            },
        );
        code
    }

    pub fn redeem_exchange_code(&self, code: &str) -> Option<Role> {
        let key = code.trim();
        let mut map = self.codes.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        let entry = map.remove(key)?;
        (entry.expires_at > now).then_some(entry.role)
    }

    pub fn mint_mcp_key(&self, session_id: &str, role: Role) -> String {
        let key = random_hex_32();
        let digest = sha256_bytes(key.as_bytes());
        let mut map = self.mcp_keys.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        while map.len() >= MAX_MCP_KEYS {
            if let Some(oldest) = map
                .iter()
                .min_by_key(|(_, v)| v.expires_at)
                .map(|(k, _)| *k)
            {
                map.remove(&oldest);
            } else {
                break;
            }
        }
        map.insert(
            digest,
            McpKeyEntry {
                session_id: session_id.to_string(),
                role,
                expires_at: now + SESSION_TTL,
            },
        );
        key
    }

    pub fn verify_mcp_auth(&self, headers: &HeaderMap) -> Option<(Role, String)> {
        if let Some(tok) = extract_bearer(headers) {
            let digest = sha256_bytes(tok.as_bytes());
            let mut map = self.mcp_keys.lock().unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            map.retain(|_, v| v.expires_at > now);
            if let Some(entry) = map.get(&digest) {
                return Some((entry.role, entry.session_id.clone()));
            }
            drop(map);
            if let Some(role) = self.verify_token(tok) {
                return Some((role, format!("web-{}", role.as_str())));
            }
        }
        let role = self.session_role(headers)?;
        Some((role, format!("web-{}", role.as_str())))
    }

    /// Returns `(role, origin, csrf_token)` including `PendingWebAuthn2fa` cookies.
    pub fn raw_session_details(&self, headers: &HeaderMap) -> Option<(Role, AuthOrigin, String)> {
        if let Some(tok) = extract_bearer(headers) {
            if tok.trim().starts_with("bm_pair_") {
                if let Some(ref dir) = self.store_dir {
                    if super::pairing::verify_paired_bearer(dir, tok).is_some() {
                        return Some((Role::Operator, AuthOrigin::PairedDevice, String::new()));
                    }
                }
                return None;
            }
            if let Some(role) = self.verify_token(tok) {
                return Some((role, AuthOrigin::TokenBearer, String::new()));
            }
        }
        let sid = extract_cookie(headers, SESSION_COOKIE)?;
        let digest = sha256_bytes(sid.as_bytes());
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = unix_now();
        let entry = map.get_mut(&digest)?;
        if entry.expires_unix <= now {
            map.remove(&digest);
            self.save_sessions_locked(&map);
            return None;
        }
        if let (Some(ref dir), Some(ref did)) = (&self.store_dir, &entry.device_id) {
            if super::pairing::is_device_revoked(dir, did) {
                map.remove(&digest);
                self.save_sessions_locked(&map);
                return None;
            }
        }
        if entry.origin == AuthOrigin::LoopbackAuto
            && headers.contains_key(axum::http::header::HOST)
            && !is_valid_loopback_host(headers)
        {
            return None;
        }
        let mut changed = false;
        if entry.csrf.is_empty() {
            entry.csrf = random_hex_32();
            changed = true;
        }
        if entry.origin != AuthOrigin::PendingWebAuthn2fa
            && entry.expires_unix.saturating_sub(now)
                < SESSION_TTL_SECS.saturating_sub(SESSION_SLIDE_SECS)
        {
            entry.expires_unix = now + SESSION_TTL_SECS;
            changed = true;
        }
        let out = (entry.role, entry.origin, entry.csrf.clone());
        if changed {
            self.save_sessions_locked(&map);
        }
        Some(out)
    }

    /// Authenticated `(role, origin, csrf)` — excludes `PendingWebAuthn2fa`.
    pub fn session_details(&self, headers: &HeaderMap) -> Option<(Role, AuthOrigin, String)> {
        let details = self.raw_session_details(headers)?;
        (details.1 != AuthOrigin::PendingWebAuthn2fa).then_some(details)
    }

    pub fn session_role(&self, headers: &HeaderMap) -> Option<Role> {
        self.session_details(headers).map(|d| d.0)
    }

    pub fn has_pending_2fa(&self, headers: &HeaderMap) -> bool {
        self.raw_session_details(headers)
            .is_some_and(|d| d.1 == AuthOrigin::PendingWebAuthn2fa)
    }

    /// Reject mutating requests under `LoopbackAuto` unless `X-Backmux-Csrf` matches.
    pub fn verify_mutation_csrf(&self, headers: &HeaderMap) -> Result<(), &'static str> {
        if let Some((_, AuthOrigin::LoopbackAuto, csrf)) = self.session_details(headers) {
            let provided = headers
                .get(CSRF_HEADER)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if !ct_eq_bytes(provided.as_bytes(), csrf.as_bytes()) {
                return Err("Missing or invalid X-Backmux-Csrf token.");
            }
        }
        Ok(())
    }

    pub fn require_step_up(&self, headers: &HeaderMap) -> Result<(), &'static str> {
        let Some((role, origin, _)) = self.session_details(headers) else {
            return Err("Operator authentication required.");
        };
        if role != Role::Operator {
            return Err("Operator authentication required.");
        }
        if origin == AuthOrigin::LoopbackAuto {
            return Err(
                "Step-up authentication required (sign in with password or run via local CLI).",
            );
        }
        Ok(())
    }
}

pub fn open_role_host(
    role: Role,
    store_dir: &Path,
    project_root: &Path,
) -> Result<api::Host, String> {
    let backmux_bin = crate::executable::resolve_installed_self_exe()
        .map_err(|e| format!("Failed to locate backmux binary: {e}"))?
        .display()
        .to_string();
    let (verbs, operator, local_account) = match role {
        Role::Operator => (
            vec![
                "acp".into(),
                "manager".into(),
                "run".into(),
                "stop".into(),
                "send".into(),
            ],
            true,
            true,
        ),
        Role::Viewer => (vec!["manager".into()], false, false),
    };
    api::Host::open(api::Config {
        session_id: format!("web-{}", role.as_str()),
        store_dir: store_dir.to_path_buf(),
        vault_path: Some(store_dir.join("vault")),
        control: true,
        verbs,
        backmux_bin,
        caller: CallerScope {
            operator,
            local_account,
            cwd: Some(project_root.to_path_buf()),
            ..Default::default()
        },
        ..Default::default()
    })
    .map_err(|e| e.to_string())
}

fn load_or_gen_token(path: &Path) -> Result<String, String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return Ok(trimmed.to_string());
        }
    }
    let token = random_hex_32();
    write_atomic_private(path, format!("{token}\n").as_bytes())?;
    Ok(token)
}

fn read_vault_secret(store_dir: &Path, name: &str) -> Result<String, String> {
    let vault = Vault::open(store_dir.join("vault")).map_err(|e| e.to_string())?;
    let val = vault
        .get(name)
        .ok_or_else(|| format!("Vault credential '{name}' not found."))?;
    let trimmed = val.trim();
    if trimmed.len() < 16 {
        return Err(format!(
            "Vault credential '{name}' must be at least 16 characters."
        ));
    }
    Ok(trimmed.to_string())
}

pub(crate) fn random_hex_32() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex_bytes(&bytes)
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn load_sessions(path: &Path, now: u64) -> HashMap<[u8; 32], PersistedSession> {
    let Ok(bytes) = std::fs::read(path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_slice::<HashMap<String, PersistedSession>>(&bytes) else {
        return HashMap::new();
    };
    raw.into_iter()
        .filter_map(|(k, v)| (v.expires_unix > now).then(|| unhex_32(&k).map(|d| (d, v)))?)
        .collect()
}

pub(crate) fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

pub(crate) fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

pub(crate) fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;

#[path = "auth_sessions.rs"]
mod sessions;
