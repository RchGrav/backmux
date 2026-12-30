//! Interoperable MCP OAuth 2.1 Protected Resource & Authorization Server store (#201).
//!
//! Persists SHA-256 hashed dynamic clients and `/mcp/todo`-scoped OAuth 2.1 grants
//! in `<store>/web/mcp_oauth_tokens.json` (`0600`), completely isolated from browser
//! OIDC / session cookies (`backmux_todo_session`) and the full `/mcp` broker.
use super::acme::write_atomic_private;
use super::api::WebState;
pub use super::mcp_oauth_handlers::{
    authorize_get_handler, authorize_post_handler, register_client_handler, revoke_handler,
    token_handler,
};
use crate::mcp::todo_server::TodoMcpRole;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[path = "mcp_oauth_util.rs"]
mod util;
pub(super) use util::{
    append_query_params, ct_eq_str, html_escape, normalize_scopes, parse_body_params, random_hex,
    sha256_hex, unix_now,
};
pub use util::{is_valid_redirect_uri, request_origin};

pub const OAUTH_STORE_FILE: &str = "mcp_oauth_tokens.json";
pub const SUPPORTED_SCOPES: &[&str] = &["todo:read", "todo:write", "todo:decide"];
pub(super) const ACCESS_TTL_SECS: u64 = 3600;
pub(super) const REFRESH_TTL_SECS: u64 = 30 * 24 * 3600;
pub(super) const CODE_TTL_SECS: u64 = 300;
pub(super) const CONSENT_TTL_SECS: u64 = 600;
pub(super) const MAX_CLIENTS: usize = 128;
const MAX_GRANTS: usize = 256;
pub(super) const MAX_PENDING: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisteredOAuthClient {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret_sha256: Option<String>,
    pub created_unix: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PersistedOAuthGrant {
    pub grant_id: String,
    pub client_id: String,
    pub client_name: String,
    pub scope: String,
    pub resource: String,
    pub access_token_sha256: String,
    pub access_expires_unix: u64,
    pub refresh_token_sha256: String,
    pub refresh_expires_unix: u64,
    pub created_unix: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct PersistedOAuthFile {
    pub clients: HashMap<String, RegisteredOAuthClient>,
    pub grants: HashMap<String, PersistedOAuthGrant>,
}

pub(super) struct PendingAuthCode {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub scope: String,
    pub resource: String,
    pub expires_unix: u64,
}

pub(super) struct PendingConsentChallenge {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub scope: String,
    pub state: String,
    pub resource: String,
    pub expires_unix: u64,
}

#[derive(Clone, Debug)]
pub struct VerifiedOAuthAccess {
    pub expires_unix: u64,
    pub grant_id: String,
    pub client_name: String,
    pub role: TodoMcpRole,
    pub scope: String,
}

/// Persistent hashed OAuth 2.1 client & grant registry (`<store>/web/mcp_oauth_tokens.json`).
pub struct McpOAuthStore {
    changes: tokio::sync::watch::Sender<()>,
    path: PathBuf,
    pub(super) persisted: Mutex<PersistedOAuthFile>,
    pub(super) codes: Mutex<HashMap<String, PendingAuthCode>>,
    pub(super) consents: Mutex<HashMap<String, PendingConsentChallenge>>,
}

impl McpOAuthStore {
    pub fn load(store_dir: &Path) -> Self {
        let path = store_dir.join("web").join(OAUTH_STORE_FILE);
        let mut data: PersistedOAuthFile = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let now = unix_now();
        data.grants.retain(|_, g| g.refresh_expires_unix > now);
        Self {
            changes: tokio::sync::watch::channel(()).0,
            path,
            persisted: Mutex::new(data),
            codes: Mutex::new(HashMap::new()),
            consents: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn save_locked(&self, data: &PersistedOAuthFile) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(data).map_err(|e| e.to_string())?;
        write_atomic_private(&self.path, &bytes).map_err(|e| e.to_string())
    }

    pub fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.changes.subscribe()
    }

    pub fn active_grant_count(&self) -> usize {
        let now = unix_now();
        let guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .grants
            .values()
            .filter(|g| g.refresh_expires_unix > now)
            .count()
    }

    pub fn list_grants_sanitized(&self) -> Vec<Value> {
        let now = unix_now();
        let guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .grants
            .values()
            .filter(|g| g.refresh_expires_unix > now)
            .map(|g| {
                json!({
                    "grant_id": g.grant_id,
                    "client_id": g.client_id,
                    "client_name": g.client_name,
                    "scope": g.scope,
                    "resource": g.resource,
                    "created_unix": g.created_unix,
                    "access_expires_unix": g.access_expires_unix,
                })
            })
            .collect()
    }

    pub fn revoke_grant_by_id(&self, grant_id: &str) -> Result<bool, String> {
        let mut guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        let before = guard.clone();
        let removed = guard.grants.remove(grant_id).is_some();
        if removed {
            if let Err(error) = self.save_locked(&guard) {
                *guard = before;
                return Err(error);
            }
            self.changes.send_replace(());
        }
        Ok(removed)
    }

    /// Revoke only tokens belonging to the authenticated OAuth client (RFC 7009).
    pub fn revoke_token(&self, raw_token: &str, client_id: &str) -> Result<Vec<String>, String> {
        let digest = sha256_hex(raw_token);
        let mut guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        let before = guard.clone();
        let ids: Vec<String> = guard
            .grants
            .iter()
            .filter(|(_, g)| {
                g.client_id == client_id
                    && (ct_eq_str(&g.access_token_sha256, &digest)
                        || ct_eq_str(&g.refresh_token_sha256, &digest))
            })
            .map(|(k, _)| k.clone())
            .collect();
        for id in &ids {
            guard.grants.remove(id);
        }
        if !ids.is_empty() {
            if let Err(error) = self.save_locked(&guard) {
                *guard = before;
                return Err(error);
            }
            self.changes.send_replace(());
        }
        Ok(ids)
    }

    pub(super) fn authenticate_client(&self, client_id: &str, secret: Option<&str>) -> bool {
        let guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .clients
            .get(client_id)
            .is_some_and(|client| match &client.client_secret_sha256 {
                Some(expected) => {
                    secret.is_some_and(|secret| ct_eq_str(expected, &sha256_hex(secret)))
                }
                None => secret.is_none(),
            })
    }

    /// Verify a Bearer access token strictly for `/mcp/todo`.
    pub fn verify_access_token(
        &self,
        raw_token: &str,
        expected_resource: &str,
    ) -> Option<VerifiedOAuthAccess> {
        let trimmed = raw_token.trim();
        if !trimmed.starts_with("bmtodo_at_") {
            return None;
        }
        let digest = sha256_hex(trimmed);
        let now = unix_now();
        let guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        for g in guard.grants.values() {
            if g.access_expires_unix > now
                && ct_eq_str(&g.access_token_sha256, &digest)
                && g.resource == expected_resource
            {
                return Some(VerifiedOAuthAccess {
                    expires_unix: g.access_expires_unix,
                    grant_id: g.grant_id.clone(),
                    client_name: g.client_name.clone(),
                    role: TodoMcpRole::from_scopes(&g.scope),
                    scope: g.scope.clone(),
                });
            }
        }
        None
    }

    pub(super) fn validate_client_redirect(
        &self,
        client_id: &str,
        redirect_uri: &str,
    ) -> Result<String, &'static str> {
        if client_id.trim().is_empty() {
            return Err("invalid client_id");
        }
        if !is_valid_redirect_uri(redirect_uri) {
            return Err("redirect_uri must use https:// or loopback http:// without fragments");
        }
        let guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(reg) = guard.clients.get(client_id) {
            if !reg.redirect_uris.iter().any(|u| u == redirect_uri) {
                return Err("redirect_uri does not match registered client");
            }
            return Ok(reg.client_name.clone());
        }
        Err("Unknown client_id; register this OAuth client first.")
    }

    pub(super) fn mint_grant_tokens(
        &self,
        client_id: String,
        client_name: String,
        scope: String,
        resource: String,
        existing_grant_id: Option<String>,
    ) -> Result<Value, String> {
        let grant = PersistedOAuthGrant {
            grant_id: existing_grant_id.unwrap_or_else(|| format!("grant_{}", random_hex(12))),
            client_id,
            client_name,
            scope,
            resource,
            access_token_sha256: String::new(),
            access_expires_unix: 0,
            refresh_token_sha256: String::new(),
            refresh_expires_unix: 0,
            created_unix: unix_now(),
        };
        let mut guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        self.issue_grant_locked(&mut guard, grant)
    }

    pub(super) fn rotate_grant_tokens(
        &self,
        raw_token: &str,
        client_id: &str,
        resource: &str,
    ) -> Result<Value, String> {
        let digest = sha256_hex(raw_token);
        let now = unix_now();
        let mut guard = self.persisted.lock().unwrap_or_else(|p| p.into_inner());
        let grant = guard
            .grants
            .values()
            .find(|g| {
                g.client_id == client_id
                    && g.resource == resource
                    && g.refresh_expires_unix > now
                    && ct_eq_str(&g.refresh_token_sha256, &digest)
            })
            .cloned()
            .ok_or("Refresh token expired, revoked, or bound to another client/resource.")?;
        // Verify and replace under the same lock so concurrent refreshes cannot both succeed.
        self.issue_grant_locked(&mut guard, grant)
    }

    fn issue_grant_locked(
        &self,
        data: &mut PersistedOAuthFile,
        mut grant: PersistedOAuthGrant,
    ) -> Result<Value, String> {
        let now = unix_now();
        let access_token = format!("bmtodo_at_{}", random_hex(32));
        let refresh_token = format!("bmtodo_rt_{}", random_hex(32));
        grant.access_token_sha256 = sha256_hex(&access_token);
        grant.access_expires_unix = now + ACCESS_TTL_SECS;
        grant.refresh_token_sha256 = sha256_hex(&refresh_token);
        grant.refresh_expires_unix = now + REFRESH_TTL_SECS;
        let scope = grant.scope.clone();
        let before = data.clone();
        data.grants.retain(|_, g| g.refresh_expires_unix > now);
        if data.grants.len() >= MAX_GRANTS && !data.grants.contains_key(&grant.grant_id) {
            return Err(
                "OAuth grant limit reached; revoke an existing grant before authorizing another.".to_owned(),
            );
        }
        data.grants.insert(grant.grant_id.clone(), grant);
        if let Err(error) = self.save_locked(data) {
            *data = before;
            return Err(error);
        }
        self.changes.send_replace(());
        Ok(json!({
            "access_token": access_token, "token_type": "Bearer",
            "expires_in": ACCESS_TTL_SECS, "refresh_token": refresh_token, "scope": scope,
        }))
    }
}

/// Count active OAuth grants from disk without holding `WebState` (used by `web.status`).
pub fn count_saved_oauth_grants(store_dir: &Path) -> usize {
    let path = store_dir.join("web").join(OAUTH_STORE_FILE);
    let now = unix_now();
    std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<PersistedOAuthFile>(&b).ok())
        .map_or(0, |f| {
            f.grants
                .values()
                .filter(|g| g.refresh_expires_unix > now)
                .count()
        })
}

/// `GET /.well-known/oauth-protected-resource` (RFC 9728).
pub async fn protected_resource_metadata(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    let origin = request_origin(&state, &headers);
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "resource": format!("{origin}/mcp/todo"),
            "authorization_servers": [origin],
            "scopes_supported": SUPPORTED_SCOPES,
            "bearer_methods_supported": ["header"],
            "resource_name": "Backmux Todo MCP",
        })),
    )
        .into_response()
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414 / MCP OAuth 2.1).
pub async fn authorization_server_metadata(
    State(state): State<WebState>,
    headers: HeaderMap,
) -> Response {
    let origin = request_origin(&state, &headers);
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({
            "issuer": origin,
            "authorization_endpoint": format!("{origin}/oauth/authorize"),
            "token_endpoint": format!("{origin}/oauth/token"),
            "registration_endpoint": format!("{origin}/oauth/register"),
            "revocation_endpoint": format!("{origin}/oauth/revoke"),
            "scopes_supported": SUPPORTED_SCOPES,
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post"],
            "code_challenge_methods_supported": ["S256"],
            "revocation_endpoint_auth_methods_supported": ["none", "client_secret_post"],
            "client_id_metadata_document_supported": false,
        })),
    )
        .into_response()
}
