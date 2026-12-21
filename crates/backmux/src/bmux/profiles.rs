//! Named agent definitions stored under `<store>/inference/agents.json`.
//!
//! Each profile explicitly distinguishes **Direct** (the harness uses its own
//! native login/config) from **Proxy** (Backmux runs a local loopback gateway
//! holding the selected vault credential and forwarding to the chosen provider
//! and model). Raw API keys are never stored here.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::gateway::{harness, Route};
use super::providers;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ConnectionMode {
    /// Launch the harness directly with its own login and configuration.
    Direct,
    /// Route the harness through Backmux's local loopback proxy (`_bmux_relay`).
    Proxy(Route),
}

impl ConnectionMode {
    pub fn summary(&self) -> String {
        match self {
            Self::Direct => "Direct (harness login)".to_string(),
            Self::Proxy(route) if route.offline => format!("Proxy (offline): {}", route.model),
            Self::Proxy(route) => format!("Proxy: {} / {}", route.provider, route.model),
        }
    }

    pub fn to_route(&self) -> Option<Route> {
        match self {
            Self::Direct => None,
            Self::Proxy(route) => Some(route.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentProfile {
    pub name: String,
    pub harness: String,
    pub connection: ConnectionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default)]
    pub keep: bool,
}

impl AgentProfile {
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err("Use an agent name with letters, numbers, '-', '_' or '.' (1-64 chars).".into());
        }
        if self.harness.trim().is_empty() || self.harness.chars().any(char::is_control) {
            return Err("Select a valid harness ID.".into());
        }
        if let Some(name) = &self.policy {
            if name.is_empty()
                || name.len() > 64
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            {
                return Err("Invalid launch policy name.".into());
            }
        }
        if let ConnectionMode::Proxy(route) = &self.connection {
            if !harness::verified_proxy(&self.harness) {
                return Err(format!(
                    "{} does not have a verified Backmux proxy route ({}). Use agent settings, or pick a proxy-verified harness such as Claude Code, Codex, OpenCode, or Gemini.",
                    self.harness,
                    harness::proxy_summary(&self.harness)
                ));
            }
            route.validate()?;
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ProfilesFile {
    #[serde(default)]
    profiles: Vec<AgentProfile>,
}

pub fn profiles_path(store: &Path) -> PathBuf {
    store.join("inference/agents.json")
}

pub fn load_profiles(store: &Path) -> Vec<AgentProfile> {
    let path = profiles_path(store);
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice::<ProfilesFile>(&bytes)
        .map(|f| f.profiles)
        .unwrap_or_default()
}

pub fn save_profiles(store: &Path, profiles: &[AgentProfile]) -> Result<(), String> {
    for p in profiles {
        p.validate()?;
    }
    let path = profiles_path(store);
    providers::write(
        &path,
        &ProfilesFile {
            profiles: profiles.to_vec(),
        },
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn find_profile(store: &Path, name: &str) -> Option<AgentProfile> {
    load_profiles(store)
        .into_iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
}

pub fn save_profile_edit(
    store: &Path,
    editing_original: Option<&str>,
    profile: AgentProfile,
) -> Result<Vec<AgentProfile>, String> {
    profile.validate()?;
    let mut list = load_profiles(store);
    let collision = list.iter().any(|p| {
        p.name.eq_ignore_ascii_case(&profile.name)
            && !editing_original.is_some_and(|old| p.name.eq_ignore_ascii_case(old))
    });
    if collision {
        return Err(format!("An agent named '{}' already exists.", profile.name));
    }
    if let Some(old) = editing_original {
        if let Some(slot) = list.iter_mut().find(|p| p.name.eq_ignore_ascii_case(old)) {
            *slot = profile;
        } else {
            list.push(profile);
        }
    } else {
        list.push(profile);
    }
    save_profiles(store, &list)?;
    Ok(list)
}

pub fn upsert_profile(store: &Path, profile: AgentProfile) -> Result<Vec<AgentProfile>, String> {
    profile.validate()?;
    let mut list = load_profiles(store);
    if let Some(slot) = list
        .iter_mut()
        .find(|p| p.name.eq_ignore_ascii_case(&profile.name))
    {
        *slot = profile;
    } else {
        list.push(profile);
    }
    save_profiles(store, &list)?;
    Ok(list)
}

pub fn rename_profile(store: &Path, old: &str, new: &str) -> Result<Vec<AgentProfile>, String> {
    let mut list = load_profiles(store);
    if list
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(new) && !p.name.eq_ignore_ascii_case(old))
    {
        return Err(format!("An agent named '{new}' already exists."));
    }
    let Some(slot) = list.iter_mut().find(|p| p.name.eq_ignore_ascii_case(old)) else {
        return Err(format!("No saved agent named '{old}'."));
    };
    slot.name = new.to_string();
    slot.validate()?;
    save_profiles(store, &list)?;
    Ok(list)
}

pub fn delete_profile(store: &Path, name: &str) -> Result<Vec<AgentProfile>, String> {
    let mut list = load_profiles(store);
    let before = list.len();
    list.retain(|p| !p.name.eq_ignore_ascii_case(name));
    if list.len() == before {
        return Err(format!("No saved agent named '{name}'."));
    }
    save_profiles(store, &list)?;
    Ok(list)
}

pub fn generate_name(harness: &str, existing: &[AgentProfile]) -> String {
    let base: String = harness
        .trim_end_matches("-acp")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let base = if base.is_empty() {
        "agent".to_string()
    } else {
        base
    };
    if !existing.iter().any(|p| p.name.eq_ignore_ascii_case(&base)) {
        return base;
    }
    for n in 2..=999 {
        let cand = format!("{base}-{n}");
        if !existing.iter().any(|p| p.name.eq_ignore_ascii_case(&cand)) {
            return cand;
        }
    }
    format!("{base}-new")
}

/// Chooses a non-colliding session/record name (`base`, `base-2`, ...) for a
/// profile launch when the user did not supply an explicit `-n <name>`.
pub fn unique_profile_session_name(store: &Path, _cwd: &Path, base: &str) -> String {
    let mut taken = std::collections::HashSet::new();
    if let Ok(rd) = std::fs::read_dir(store.join("records")) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if let Some(name) = v["name"].as_str().filter(|s| !s.is_empty()) {
                        taken.insert(name.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(store.join("logs")) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.ends_with(".acp.name"))
            {
                if let Ok(s) = std::fs::read_to_string(&path) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        taken.insert(trimmed.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    if !taken.contains(&base.to_ascii_lowercase()) {
        return base.to_string();
    }
    for n in 2..10_000 {
        let cand = format!("{base}-{n}");
        if !taken.contains(&cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    base.to_string()
}

/// Resolves a deterministic launch name for `Ctrl-Space /` and named profiles:
/// reclaims `<base>` when no live running record uses it, or allocates the
/// lowest free `<base>-2..N` when `<base>` is currently running.
pub fn resolve_deterministic_launch_name(store: &Path, base: &str) -> String {
    let mut live_taken = std::collections::HashSet::new();
    for dir in [store.to_path_buf(), store.join("runs"), store.join("records")] {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                continue;
            };
            let Some(name) = v["name"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let state = v["state"].as_str().unwrap_or("");
            let ended = v["ended_at"].as_str().is_some_and(|s| !s.is_empty());
            let is_live = if state.is_empty() {
                !ended
            } else {
                state == "running" && !ended
            };
            if is_live {
                live_taken.insert(name.to_ascii_lowercase());
            }
        }
    }
    let trimmed = base.trim();
    let stem = if trimmed.is_empty() { "agent" } else { trimmed };
    if !live_taken.contains(&stem.to_ascii_lowercase()) {
        return stem.to_string();
    }
    for n in 2..10_000 {
        let cand = format!("{stem}-{n}");
        if !live_taken.contains(&cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    stem.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_direct_and_proxy_profiles_and_rejects_unverified_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let direct = AgentProfile {
            name: "opencode-direct".into(),
            harness: "opencode".into(),
            connection: ConnectionMode::Direct,
            cwd: None,
            policy: None,
            keep: true,
        };
        let proxy = AgentProfile {
            name: "claude-venice".into(),
            harness: "claude-acp".into(),
            connection: ConnectionMode::Proxy(crate::bmux::gateway::Route {
                provider: "venice".into(),
                model: "deepseek-v4-1-flash-uncensored".into(),
                ..Default::default()
            }),
            cwd: Some("/tmp".into()),
            policy: None,
            keep: false,
        };
        upsert_profile(dir.path(), direct.clone()).unwrap();
        upsert_profile(dir.path(), proxy.clone()).unwrap();
        let loaded = load_profiles(dir.path());
        assert_eq!(loaded, vec![direct, proxy]);

        // Unverified proxy harness (amp-acp) must be rejected with clear guidance.
        let bad = AgentProfile {
            name: "amp-venice".into(),
            harness: "amp-acp".into(),
            connection: ConnectionMode::Proxy(crate::bmux::gateway::Route {
                provider: "venice".into(),
                model: "deepseek-v4-1-flash-uncensored".into(),
                ..Default::default()
            }),
            cwd: None,
            policy: None,
            keep: false,
        };
        let err = upsert_profile(dir.path(), bad).unwrap_err();
        assert!(err.contains("Use agent settings") && err.contains("amp-acp"), "{err}");

        rename_profile(dir.path(), "claude-venice", "deepseek-coder").unwrap();
        assert!(find_profile(dir.path(), "deepseek-coder").is_some());
        delete_profile(dir.path(), "deepseek-coder").unwrap();
        assert_eq!(load_profiles(dir.path()).len(), 1);
    }

    #[test]
    fn unique_profile_session_name_avoids_existing_records_and_acp_names() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        let cwd = store.join("work");
        std::fs::create_dir_all(store.join("records")).unwrap();
        std::fs::create_dir_all(store.join("logs")).unwrap();
        std::fs::create_dir_all(&cwd).unwrap();
        assert_eq!(unique_profile_session_name(store, &cwd, "coder"), "coder");

        std::fs::write(
            store.join("records/a1b2c3d4e5f6.json"),
            r#"{"id":"a1b2c3d4e5f6","name":"coder"}"#,
        )
        .unwrap();
        assert_eq!(unique_profile_session_name(store, &cwd, "coder"), "coder-2");

        std::fs::write(store.join("logs/b2c3d4e5f6a1.acp.name"), "coder-2\n").unwrap();
        assert_eq!(unique_profile_session_name(store, &cwd, "coder"), "coder-3");
    }

    #[test]
    fn resolve_deterministic_launch_name_reclaims_idle_and_numbers_running() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path();
        assert_eq!(resolve_deterministic_launch_name(store, "omega"), "omega");

        // Ended record is reclaimed immediately as `omega`.
        std::fs::write(
            store.join("a1b2c3d4e5f6.json"),
            r#"{"id":"a1b2c3d4e5f6","name":"omega","state":"exited","ended_at":"2026-12-21T00:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(resolve_deterministic_launch_name(store, "omega"), "omega");

        // Running `omega` yields deterministic `omega-2`.
        std::fs::write(
            store.join("b2c3d4e5f6a1.json"),
            r#"{"id":"b2c3d4e5f6a1","name":"omega","state":"running"}"#,
        )
        .unwrap();
        assert_eq!(resolve_deterministic_launch_name(store, "omega"), "omega-2");

        // Running `omega-2` + ended `omega-3` -> reclaims `omega-3`.
        std::fs::write(
            store.join("c3d4e5f6a1b2.json"),
            r#"{"id":"c3d4e5f6a1b2","name":"omega-2","state":"running"}"#,
        )
        .unwrap();
        std::fs::write(
            store.join("d4e5f6a1b2c3.json"),
            r#"{"id":"d4e5f6a1b2c3","name":"omega-3","state":"exited"}"#,
        )
        .unwrap();
        assert_eq!(resolve_deterministic_launch_name(store, "omega"), "omega-3");
    }
}
