//! Official ACP agent registry loader and 24-hour cache.
//!
//! Fetches `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`
//! (overridable via `BACKMUX_ACP_REGISTRY_URL` or local `BACKMUX_ACP_REGISTRY_FILE`),
//! caches it at `~/.cache/backmux/acp-registry.json` (`0600`) for 24 hours, and
//! falls back to the cached copy or built-in harnesses when offline.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

pub use crate::acp::registry_detect::{
    detect_agent, detect_registry_agents, env_vec, find_on_path, is_executable, package_argv,
    resolve_installed_agent, AgentAvailability, AgentEntry, InstallMethod, InstallSource,
};

pub const DEFAULT_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
pub const REGISTRY_CACHE_TTL: Duration = Duration::from_secs(86_400);
pub const ENV_REGISTRY_URL: &str = "BACKMUX_ACP_REGISTRY_URL";
pub const ENV_REGISTRY_FILE: &str = "BACKMUX_ACP_REGISTRY_FILE";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpRegistry {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub agents: Vec<RegistryAgent>,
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
    #[serde(default)]
    pub distribution: Distribution,
}

impl RegistryAgent {
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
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

/// Validates that a registry `cmd` is a safe relative path without traversal.
pub fn safe_relative_cmd(cmd: &str) -> Option<PathBuf> {
    let p = Path::new(cmd);
    if p.is_absolute() || cmd.is_empty() {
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

/// Extracts the host (or `"local file"`) from a download URL for confirmation prompts.
pub fn host_from_url(url: &str) -> String {
    if url.starts_with("file://") || url.starts_with('/') {
        return "local file".to_string();
    }
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.is_empty() {
        url.to_string()
    } else {
        host_port.to_string()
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
        agents: vec![
            RegistryAgent {
                id: "claude".into(),
                name: "Claude Code".into(),
                version: "latest".into(),
                description: "Anthropic Claude ACP adapter".into(),
                distribution: Distribution {
                    npx: Some(pkg("@agentclientprotocol/claude-agent-acp", &[])),
                    ..Distribution::default()
                },
            },
            RegistryAgent {
                id: "codex".into(),
                name: "Codex".into(),
                version: "latest".into(),
                description: "OpenAI Codex ACP adapter".into(),
                distribution: Distribution {
                    npx: Some(pkg("@agentclientprotocol/codex-acp", &[])),
                    ..Distribution::default()
                },
            },
            RegistryAgent {
                id: "gemini".into(),
                name: "Gemini CLI".into(),
                version: "latest".into(),
                description: "Google Gemini CLI".into(),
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
                distribution: Distribution::default(),
            },
            RegistryAgent {
                id: "agy".into(),
                name: "Antigravity".into(),
                version: "latest".into(),
                description: "Antigravity ACP server".into(),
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

fn write_cache_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("cannot create cache dir: {e}"))?;
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("cannot open cache temp file: {e}"))?;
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

fn fetch_url_text(url: &str, enforce_https: bool) -> Result<String, String> {
    if let Some(local) = url.strip_prefix("file://") {
        return fs::read_to_string(local).map_err(|e| format!("cannot read {local}: {e}"));
    }
    let mut curl = Command::new("curl");
    if enforce_https {
        curl.args(["--proto", "=https", "--tlsv1.2"]);
    }
    curl.args(["--max-time", "10", "-fsSL", url])
        .stdin(Stdio::null());
    if let Ok(out) = curl.output() {
        if out.status.success() {
            return String::from_utf8(out.stdout)
                .map_err(|e| format!("registry response is not UTF-8: {e}"));
        }
    }
    let mut wget = Command::new("wget");
    if enforce_https {
        wget.args(["--https-only", "--secure-protocol=TLSv1_2"]);
    }
    wget.args(["-T", "10", "-qO-", url]).stdin(Stdio::null());
    let out = wget
        .output()
        .map_err(|e| format!("cannot fetch ACP registry: {e}"))?;
    if !out.status.success() {
        return Err(format!("ACP registry fetch exited with {}", out.status));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("registry response is not UTF-8: {e}"))
}

/// Loads the ACP registry with explicit override file, URL, and cache TTL.
pub fn load_registry_with(
    home: &Path,
    file_override: Option<&Path>,
    url_override: Option<&str>,
    ttl: Duration,
) -> AcpRegistry {
    if let Some(file) = file_override {
        if let Ok(text) = fs::read_to_string(file) {
            if let Ok(reg) = parse_registry(&text) {
                return reg;
            }
        }
        return builtin_fallback_registry();
    }

    let cpath = cache_path(home);
    if cache_is_fresh(&cpath, ttl) {
        if let Ok(text) = fs::read_to_string(&cpath) {
            if let Ok(reg) = parse_registry(&text) {
                return reg;
            }
        }
    }

    let (url, enforce_https) = match url_override {
        Some(u) if !u.is_empty() => (u, false),
        _ => (DEFAULT_REGISTRY_URL, true),
    };
    if let Ok(text) = fetch_url_text(url, enforce_https) {
        if let Ok(reg) = parse_registry(&text) {
            let _ = write_cache_atomic(&cpath, &text);
            return reg;
        }
    }

    if let Ok(text) = fs::read_to_string(&cpath) {
        if let Ok(reg) = parse_registry(&text) {
            return reg;
        }
    }
    builtin_fallback_registry()
}

/// Loads the ACP registry using environment overrides and the 24-hour cache.
pub fn load_registry(home: &Path) -> AcpRegistry {
    let file = std::env::var_os(ENV_REGISTRY_FILE)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let url = std::env::var(ENV_REGISTRY_URL).ok().filter(|v| !v.is_empty());
    load_registry_with(home, file.as_deref(), url.as_deref(), REGISTRY_CACHE_TTL)
}
