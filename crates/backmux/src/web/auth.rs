//! Token authentication, session cookies, Origin checks, and role-scoped API hosts.
use super::acme::write_atomic_private;
use crate::api::{self, CallerScope};
use crate::vault::Vault;
use axum::http::{header, HeaderMap};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const SESSION_COOKIE: &str = "backmux_todo_session";
pub(crate) const SESSION_TTL: Duration = Duration::from_secs(24 * 3600);
const EXCHANGE_TTL: Duration = Duration::from_secs(60);
const MAX_MCP_KEYS: usize = 256;

/// Access role granted to a browser or WebSocket client.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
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

/// Strictly read-only actions permitted for viewer sessions.
pub const VIEWER_ALLOWED_ACTIONS: &[&str] = &[
    "project.current",
    "todo.status",
    "todo.list",
    "todo.show",
    "todo.runs",
    "todo.preview",
    "todo.skills",
    "todo.asset",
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
                | "todo.status"
                | "todo.list"
                | "todo.show"
                | "todo.create"
                | "todo.update"
                | "todo.runs"
                | "todo.preview"
                | "todo.skills"
                | "todo.asset"
                | "todo.init"
                | "todo.deploy"
                | "todo.run"
                | "todo.stop"
                | "todo.export"
                | "todo.import"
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
                | "process.list"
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

struct SessionEntry {
    role: Role,
    expires_at: Instant,
}

struct McpKeyEntry {
    session_id: String,
    role: Role,
    expires_at: Instant,
}

/// Manages operator/viewer tokens, hashed MCP session keys, and HTTP session cookies.
pub struct AuthStore {
    operator_hash: [u8; 32],
    viewer_hash: Option<[u8; 32]>,
    sessions: Mutex<HashMap<String, SessionEntry>>,
    codes: Mutex<HashMap<String, SessionEntry>>,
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

        let store = Arc::new(Self {
            operator_hash: sha256_bytes(op_token.as_bytes()),
            viewer_hash: viewer_token.as_deref().map(|t| sha256_bytes(t.as_bytes())),
            sessions: Mutex::new(HashMap::new()),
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

    pub fn create_session(&self, role: Role) -> String {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let sid: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        map.insert(
            sid.clone(),
            SessionEntry {
                role,
                expires_at: now + SESSION_TTL,
            },
        );
        sid
    }

    pub fn revoke_session(&self, sid: &str) {
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        map.remove(sid);
    }

    pub fn create_exchange_code(&self, role: Role) -> String {
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let code: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut map = self.codes.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        map.retain(|_, v| v.expires_at > now);
        map.insert(
            code.clone(),
            SessionEntry {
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
        let mut bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut bytes);
        let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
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
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if let Some(token) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
                let tok = token.trim();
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
        }
        let role = self.session_role(headers)?;
        Some((role, format!("web-{}", role.as_str())))
    }

    pub fn session_role(&self, headers: &HeaderMap) -> Option<Role> {
        if let Some(auth) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
            if let Some(token) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
                if let Some(role) = self.verify_token(token) {
                    return Some(role);
                }
            }
        }
        let sid = extract_cookie(headers, SESSION_COOKIE)?;
        let mut map = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        let now = Instant::now();
        let entry = map.get(sid)?;
        if entry.expires_at <= now {
            map.remove(sid);
            return None;
        }
        Some(entry.role)
    }
}

pub fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let raw = headers.get(header::COOKIE)?.to_str().ok()?;
    for pair in raw.split(';') {
        let trimmed = pair.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == name {
                return Some(v.trim());
            }
        }
    }
    None
}

/// Reject cross-origin state-changing requests when an `Origin` header is supplied.
pub fn check_same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true; // Non-browser CLI/API clients omit Origin.
    };
    let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let origin_host = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))
        .map(|rest| rest.split('/').next().unwrap_or(rest));
    origin_host.is_some_and(|oh| oh.eq_ignore_ascii_case(host.trim()))
}

pub fn open_role_host(
    role: Role,
    store_dir: &Path,
    project_root: &Path,
) -> Result<api::Host, String> {
    let backmux_bin = std::env::current_exe()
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
    let cfg = api::Config {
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
    };
    api::Host::open(cfg).map_err(|e| e.to_string())
}

fn load_or_gen_token(path: &Path) -> Result<String, String> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return Ok(trimmed.to_string());
        }
    }
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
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
        return Err(format!("Vault credential '{name}' must be at least 16 characters."));
    }
    Ok(trimmed.to_string())
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exchange_code_is_single_use() {
        let store = AuthStore {
            operator_hash: sha256_bytes(b"op-token-example"),
            viewer_hash: None,
            sessions: Mutex::new(HashMap::new()),
            codes: Mutex::new(HashMap::new()),
            mcp_keys: Mutex::new(HashMap::new()),
            operator_token_path: None,
            viewer_token_path: None,
        };
        let code = store.create_exchange_code(Role::Operator);
        assert_eq!(code.len(), 64);
        assert_eq!(store.redeem_exchange_code(&code), Some(Role::Operator));
        assert_eq!(store.redeem_exchange_code(&code), None);
        assert_eq!(store.redeem_exchange_code("nonexistent"), None);
    }
}
