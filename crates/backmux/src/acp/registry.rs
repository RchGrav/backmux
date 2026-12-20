//! Official ACP agent registry loader and 24-hour cache.
//!
//! Fetches `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`
//! (overridable via `BACKMUX_ACP_REGISTRY_URL` or local `BACKMUX_ACP_REGISTRY_FILE`),
//! caches HTTPS responses at `~/.cache/backmux/acp-registry.json` (`0600`) for
//! 24 hours, and falls back to the cached copy or built-in harnesses when offline.

mod icons;
pub use icons::harness_icon;

use std::collections::BTreeMap;

use crate::acp::harnesses::{
    CLAUDE_ACP_NPX_PACKAGE, CLAUDE_ACP_VERSION, CODEX_ACP_NPX_PACKAGE, CODEX_ACP_VERSION,
};
pub use crate::acp::home::{resolve_home_dir, resolve_home_from};
use std::fs::{self, DirBuilder};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use crate::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use crate::acp::probe::CancelPipe;

use serde::{Deserialize, Serialize};

pub use crate::acp::registry_detect::{
    detect_agent, detect_registry_agents, env_vec, find_harness_cli, find_on_path, is_exact_semver,
    is_executable, is_pinned_package, package_argv, resolve_installed_agent, AgentAvailability,
    AgentEntry, ApprovedBinary, ApprovedMarker, InstallMethod, InstallSource, ResolvedAgentLaunch,
};
pub use crate::acp::registry_net::{
    fetch_url_text, is_forbidden_env_key, parse_https_host, validate_archive_url,
    validate_registry_env, wait_child_cancellable,
};

pub const DEFAULT_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
pub const REGISTRY_CACHE_TTL: Duration = Duration::from_secs(86_400);
pub const ENV_REGISTRY_URL: &str = "BACKMUX_ACP_REGISTRY_URL";
pub const ENV_REGISTRY_FILE: &str = "BACKMUX_ACP_REGISTRY_FILE";

static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpRegistry {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub agents: Vec<RegistryAgent>,
    /// True only when loaded from an explicit `BACKMUX_ACP_REGISTRY_FILE` override.
    #[serde(skip)]
    pub source_is_local_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryAgent {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub distribution: Distribution,
}

impl RegistryAgent {
    pub fn display_name(&self) -> &str {
        crate::acp::harnesses::registry_label(&self.id, &self.name)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Distribution {
    #[serde(default)]
    pub binary: BTreeMap<String, BinaryDist>,
    #[serde(default)]
    pub npx: Option<PackageDist>,
    #[serde(default)]
    pub uvx: Option<PackageDist>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryDist {
    pub archive: String,
    pub cmd: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageDist {
    pub package: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Platform {
    pub os: String,
    pub arch: String,
}

impl Platform {
    pub fn current() -> Self {
        let os = match std::env::consts::OS {
            "macos" => "darwin",
            other => other,
        };
        let arch = match std::env::consts::ARCH {
            "arm64" => "aarch64",
            "amd64" => "x86_64",
            other => other,
        };
        Self {
            os: os.to_string(),
            arch: arch.to_string(),
        }
    }

    pub fn key(&self) -> String {
        format!("{}-{}", self.os, self.arch)
    }
}

pub fn cache_path(home: &Path) -> PathBuf {
    home.join(".cache/backmux/acp-registry.json")
}

pub fn agents_cache_root(home: &Path) -> PathBuf {
    home.join(".cache/backmux/agents")
}

pub fn agent_install_dir(home: &Path, id: &str, version: &str) -> PathBuf {
    let ver = if version.is_empty() { "latest" } else { version };
    agents_cache_root(home).join(id).join(ver)
}

/// Validates a single path segment (`id` or `version`) so it cannot escape
/// `~/.cache/backmux/agents/`.
pub fn safe_path_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 128
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.bytes().any(|b| b.is_ascii_control())
}

/// Validates that a registry `cmd` is a safe relative path without traversal.
pub fn safe_relative_cmd(cmd: &str) -> Option<PathBuf> {
    let p = Path::new(cmd);
    if p.is_absolute() || cmd.is_empty() || cmd.contains('\\') {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => clean.push(part),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Parses `registry.json` text into an `AcpRegistry`.
pub fn parse_registry(json_text: &str) -> Result<AcpRegistry, String> {
    serde_json::from_str::<AcpRegistry>(json_text)
        .map_err(|e| format!("invalid ACP registry JSON: {e}"))
}

/// Built-in minimal fallback when offline and no cache file exists.
pub fn builtin_fallback_registry() -> AcpRegistry {
    let pkg = |name: &str, args: &[&str]| PackageDist {
        package: name.to_string(),
        args: args.iter().map(|s| (*s).to_string()).collect(),
        env: BTreeMap::new(),
    };
    AcpRegistry {
        version: "fallback".to_string(),
        source_is_local_file: false,
        agents: vec![
            RegistryAgent {
                id: "claude".into(),
                name: "Claude Code".into(),
                version: CLAUDE_ACP_VERSION.into(),
                description: "Anthropic Claude ACP adapter".into(),
                icon: None,
                distribution: Distribution {
                    npx: Some(pkg(CLAUDE_ACP_NPX_PACKAGE, &[])),
                    ..Distribution::default()
                },
            },
            RegistryAgent {
                id: "codex".into(),
                name: "Codex".into(),
                version: CODEX_ACP_VERSION.into(),
                description: "OpenAI Codex ACP adapter".into(),
                icon: None,
                distribution: Distribution {
                    npx: Some(pkg(CODEX_ACP_NPX_PACKAGE, &[])),
                    ..Distribution::default()
                },
            },
            RegistryAgent {
                id: "gemini".into(),
                name: "Gemini CLI".into(),
                version: "latest".into(),
                description: "Google Gemini CLI".into(),
                icon: None,
                distribution: Distribution {
                    npx: Some(pkg("@google/gemini-cli", &["--acp"])),
                    ..Distribution::default()
                },
            },
            RegistryAgent {
                id: "opencode".into(),
                name: "OpenCode".into(),
                version: "latest".into(),
                description: "OpenCode ACP agent".into(),
                icon: None,
                distribution: Distribution::default(),
            },
            RegistryAgent {
                id: "agy".into(),
                name: "Antigravity".into(),
                version: "latest".into(),
                description: "Antigravity ACP server".into(),
                icon: None,
                distribution: Distribution::default(),
            },
        ],
    }
}

fn cache_is_fresh(path: &Path, ttl: Duration) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(mtime) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(mtime)
        .is_ok_and(|age| age < ttl)
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| format!("cannot create private dir {}: {e}", dir.display()))?;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    Ok(())
}

fn write_cache_atomic(path: &Path, content: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!(
            "refusing to write registry cache to non-absolute path: {}",
            path.display()
        ));
    }
    if let Some(parent) = path.parent() {
        ensure_private_dir(parent)?;
    }
    let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("cannot open cache temp file: {e}"))?;
    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    file.write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("cannot write registry cache: {e}")
        })?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot replace registry cache: {e}")
    })
}

/// Pins known npm-distributed ACP adapters in live/cached registries to the
/// single version constants in `harnesses.rs` so registry installs, npx starts,
/// and remote deploys all run the exact same vetted adapter version.
pub(crate) fn apply_pinned_adapter_versions(reg: &mut AcpRegistry) {
    for agent in &mut reg.agents {
        let pin = match agent.id.as_str() {
            "claude-acp" | "claude" => Some((CLAUDE_ACP_VERSION, CLAUDE_ACP_NPX_PACKAGE)),
            "codex-acp" | "codex" => Some((CODEX_ACP_VERSION, CODEX_ACP_NPX_PACKAGE)),
            _ => None,
        };
        if let Some((ver, pkg_spec)) = pin {
            if agent.version != ver {
                agent.version = ver.to_string();
                agent.distribution.binary.clear();
                agent.distribution.npx = Some(PackageDist {
                    package: pkg_spec.to_string(),
                    args: Vec::new(),
                    env: BTreeMap::new(),
                });
            }
        }
    }
}

// A syntactically valid error response or truncated inventory must never
// replace the last usable registry.
fn usable_registry(text: &str) -> Result<AcpRegistry, String> {
    let reg = parse_registry(text)?;
    let mut seen = std::collections::HashSet::new();
    if reg.agents.is_empty() || reg.agents.iter().any(|a| !safe_path_segment(&a.id)
        || !seen.insert(a.id.to_ascii_lowercase()) || (!a.version.is_empty() && !safe_path_segment(&a.version))) {
        return Err("Invalid ACP registry inventory.".into());
    }
    Ok(reg)
}

/// Loads the ACP registry with explicit override file, URL, cache TTL, and cancel handle.
pub fn load_registry_cancellable(
    home: &Path,
    file_override: Option<&Path>,
    url_override: Option<&str>,
    ttl: Duration,
    cancel: &CancelPipe,
) -> AcpRegistry {
    if let Some(file) = file_override {
        if let Ok(text) = fs::read_to_string(file) {
            if let Ok(mut reg) = usable_registry(&text) {
                reg.source_is_local_file = true;
                return reg;
            }
        }
        return load_registry_cached_only_with(home, None);
    }

    let cpath = home.is_absolute().then(|| cache_path(home));
    if let Some(ref cp) = cpath {
        if cache_is_fresh(cp, ttl) {
            if let Ok(text) = fs::read_to_string(cp) {
                if let Ok(mut reg) = usable_registry(&text) {
                    apply_pinned_adapter_versions(&mut reg);
                    return reg;
                }
            }
        }
    }

    let url = url_override
        .filter(|u| !u.is_empty())
        .unwrap_or(DEFAULT_REGISTRY_URL);
    if let Ok((text, is_https)) = fetch_url_text(url, cancel) {
        if let Ok(mut reg) = usable_registry(&text) {
            if is_https {
                if let Some(ref cp) = cpath {
                    let _ = write_cache_atomic(cp, &text);
                }
            }
            apply_pinned_adapter_versions(&mut reg);
            return reg;
        }
    }

    if let Some(ref cp) = cpath {
        if let Ok(text) = fs::read_to_string(cp) {
            if let Ok(mut reg) = usable_registry(&text) {
                apply_pinned_adapter_versions(&mut reg);
                return reg;
            }
        }
    }
    builtin_fallback_registry()
}

/// Loads the ACP registry with explicit override file, URL, and cache TTL.
pub fn load_registry_with(
    home: &Path,
    file_override: Option<&Path>,
    url_override: Option<&str>,
    ttl: Duration,
) -> AcpRegistry {
    let cancel = CancelPipe::new_or_unarmed();
    load_registry_cancellable(home, file_override, url_override, ttl, &cancel)
}

/// A launch is a refresh opportunity, even if the user never opens /agent.
/// History and agent requests also check the TTL in long-running interfaces.
pub fn refresh_if_due(home: PathBuf) {
    if std::env::var_os(ENV_REGISTRY_FILE).is_some() || cache_is_fresh(&cache_path(&home), REGISTRY_CACHE_TTL) {
        return;
    }
    let _ = std::thread::Builder::new().name("registry-refresh".into()).spawn(move || {
        load_registry(&home);
    });
}

/// Loads the ACP registry using environment overrides and the 24-hour cache.
pub fn load_registry(home: &Path) -> AcpRegistry {
    let cancel = CancelPipe::new_or_unarmed();
    load_registry_env_cancellable(home, &cancel)
}

/// Loads the ACP registry from disk ONLY (never makes a network request):
/// uses `file_override` if provided and readable, else any existing cache file
/// at `~/.cache/backmux/acp-registry.json` regardless of age, else the built-in
/// fallback registry.
pub fn load_registry_cached_only_with(home: &Path, file_override: Option<&Path>) -> AcpRegistry {
    if let Some(file) = file_override {
        if let Ok(text) = fs::read_to_string(file) {
            if let Ok(mut reg) = usable_registry(&text) {
                reg.source_is_local_file = true;
                return reg;
            }
        }
        return load_registry_cached_only_with(home, None);
    }
    if home.is_absolute() {
        let cpath = cache_path(home);
        if let Ok(text) = fs::read_to_string(&cpath) {
            if let Ok(mut reg) = usable_registry(&text) {
                apply_pinned_adapter_versions(&mut reg);
                return reg;
            }
        }
    }
    builtin_fallback_registry()
}

/// Loads the ACP registry from disk ONLY using `BACKMUX_ACP_REGISTRY_FILE` or
/// the existing local cache (zero network requests).
pub fn load_registry_cached_only(home: &Path) -> AcpRegistry {
    let file = std::env::var_os(ENV_REGISTRY_FILE)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    load_registry_cached_only_with(home, file.as_deref())
}

/// Loads the ACP registry using environment overrides, honoring `cancel`.
pub fn load_registry_env_cancellable(home: &Path, cancel: &CancelPipe) -> AcpRegistry {
    let file = std::env::var_os(ENV_REGISTRY_FILE)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let url = std::env::var(ENV_REGISTRY_URL).ok().filter(|v| !v.is_empty());
    load_registry_cancellable(home, file.as_deref(), url.as_deref(), REGISTRY_CACHE_TTL, cancel)
}

#[cfg(test)]
mod pin_tests {
    use super::*;

    #[test]
    fn pins_unvetted_remote_claude_and_codex_versions_to_harness_constants() {
        let mut reg = parse_registry(
            r#"{
                "version": "1",
                "agents": [
                    {
                        "id": "claude-acp",
                        "name": "Claude",
                        "version": "0.117.0",
                        "distribution": {
                            "binary": { "linux-x86_64": { "archive": "https://example.com/a.tar.gz", "cmd": "./c" } },
                            "npx": { "package": "@agentclientprotocol/claude-agent-acp@0.117.0" }
                        }
                    },
                    {
                        "id": "codex-acp",
                        "name": "Codex",
                        "version": "2.99.0",
                        "distribution": {
                            "npx": { "package": "@agentclientprotocol/codex-acp@2.99.0" }
                        }
                    }
                ]
            }"#,
        )
        .unwrap();
        apply_pinned_adapter_versions(&mut reg);
        let claude = reg.agents.iter().find(|a| a.id == "claude-acp").unwrap();
        assert_eq!(claude.version, CLAUDE_ACP_VERSION);
        assert!(claude.distribution.binary.is_empty());
        assert_eq!(
            claude.distribution.npx.as_ref().unwrap().package,
            CLAUDE_ACP_NPX_PACKAGE
        );
        let codex = reg.agents.iter().find(|a| a.id == "codex-acp").unwrap();
        assert_eq!(codex.version, CODEX_ACP_VERSION);
        assert_eq!(
            codex.distribution.npx.as_ref().unwrap().package,
            CODEX_ACP_NPX_PACKAGE
        );
    }
}
