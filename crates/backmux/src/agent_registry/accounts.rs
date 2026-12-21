//! Activated-account and Vault-key discovery for native agent harnesses.
//! Filters the multi-angle Agents Menu strictly to harnesses backed by a real
//! local sign-in or a key stored in the Backmux Vault.
use super::all_harnesses;
use crate::vault::Vault;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum AccessKind {
    OAuthAccount = 0,
    VaultKey = 1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAccess {
    pub harness: String,
    pub kind: AccessKind,
    /// Human-readable label shown in the Agents Menu (e.g. "OAuth account" or "Vault key: ANTHROPIC_API_KEY").
    pub label: String,
    /// Vault entry name or auth file marker name (never secret values).
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

fn local_account_markers(harness_id: &str) -> &'static [&'static str] {
    match harness_id {
        "claude" => &[".claude/.credentials.json", ".claude.json"],
        "codex" => &[".codex/auth.json"],
        "gemini" => &[".gemini/oauth_creds.json"],
        "agy" => &[".config/antigravity/auth.json", ".gemini/oauth_creds.json"],
        "opencode" => &[".local/share/opencode/auth.json"],
        "goose" => &[".config/goose/profiles.yaml"],
        _ => &[],
    }
}

/// Discovers activated local accounts under `home` and matching keys from
/// already-authorized Vault `previews` (never opens the Vault directly).
pub fn discover_access_from_previews(home: &Path, previews: &[(String, String)]) -> Vec<AgentAccess> {
    let mut out = Vec::new();
    for h in all_harnesses() {
        for rel in local_account_markers(h.id) {
            if home.join(rel).is_file() {
                out.push(AgentAccess {
                    harness: h.id.to_string(),
                    kind: AccessKind::OAuthAccount,
                    label: "OAuth account".to_string(),
                    source: (*rel).to_string(),
                    preview: None,
                });
                break;
            }
        }
        for &(env_var, vault_name) in h.secret_mappings {
            if let Some((_, preview)) = previews.iter().find(|(n, _)| n == vault_name) {
                out.push(AgentAccess {
                    harness: h.id.to_string(),
                    kind: AccessKind::VaultKey,
                    label: format!("Vault key: {env_var}"),
                    source: vault_name.to_string(),
                    preview: Some(preview.clone()),
                });
            }
        }
    }
    out
}

/// Discovers activated local accounts under `home` and matching keys in `vault` (if opened).
pub fn discover_access(home: &Path, vault: Option<&Vault>) -> Vec<AgentAccess> {
    let previews = vault.map(|v| v.previews()).unwrap_or_default();
    discover_access_from_previews(home, &previews)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_local_account_files_and_vault_keys_without_leaking_values() {
        let dir = tempfile::tempdir().unwrap();
        let codex_auth = dir.path().join(".codex/auth.json");
        std::fs::create_dir_all(codex_auth.parent().unwrap()).unwrap();
        std::fs::write(&codex_auth, "{}").unwrap();
        let vpath = dir.path().join("vault");
        let mut vault = Vault::open(&vpath).unwrap();
        vault.set("anthropic-api-key", "sk-ant-supersecret-12345").unwrap();
        let found = discover_access(dir.path(), Some(&vault));
        let codex = found.iter().find(|a| a.harness == "codex").unwrap();
        assert_eq!(codex.kind, AccessKind::OAuthAccount);
        let claude = found.iter().find(|a| a.harness == "claude").unwrap();
        assert_eq!(claude.kind, AccessKind::VaultKey);
        assert_eq!(claude.label, "Vault key: ANTHROPIC_API_KEY");
        let json = serde_json::to_string(&found).unwrap();
        assert!(!json.contains("supersecret"));
    }
}
