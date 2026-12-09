//! Official ACP agent registry loader and 24-hour cache.
//!
//! Fetches `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`
//! (overridable via `BACKMUX_ACP_REGISTRY_URL` or local `BACKMUX_ACP_REGISTRY_FILE`),
//! caches HTTPS responses at `~/.cache/backmux/acp-registry.json` (`0600`) for
//! 24 hours, and falls back to the cached copy or built-in harnesses when offline.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

pub use crate::acp::registry_detect::{
    detect_agent, detect_registry_agents, env_vec, find_on_path, is_executable, is_pinned_package,
    package_argv, resolve_installed_agent, AgentAvailability, AgentEntry, ApprovedMarker,
    InstallMethod, InstallSource, ResolvedAgentLaunch,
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

/// Refuses registry environment variables that alter loading, shells, proxies,
/// or TLS trust (case-insensitive).
pub fn is_forbidden_env_key(key: &str) -> bool {
    let upper = key.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "PATH"
            | "NODE_OPTIONS"
            | "PYTHONPATH"
            | "BASH_ENV"
            | "SSL_CERT_FILE"
            | "NODE_EXTRA_CA_CERTS"
    ) || upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.ends_with("_PROXY")
}

/// Validates all environment entries from a registry distribution.
pub fn validate_registry_env(env: &BTreeMap<String, String>) -> Result<(), String> {
    for (k, v) in env {
        let mut bytes = k.bytes();
        let valid_name = bytes
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid_name {
            return Err(format!("invalid environment variable name in registry: '{k}'"));
        }
        if is_forbidden_env_key(k) {
            return Err(format!("refused dangerous environment variable '{k}' from registry"));
        }
        if v.bytes().any(|b| matches!(b, b'\0' | b'\n' | b'\r')) {
            return Err(format!("invalid value for environment variable '{k}' in registry"));
        }
    }
    Ok(())
}

/// Parses an `https://` URL and returns its validated host (or `[ipv6]`).
/// Strips `#fragment` and `?query` before authority parsing and rejects any
/// `@` userinfo, control characters, or malformed host/port.
pub fn parse_https_host(url: &str) -> Result<String, String> {
    if url.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return Err("archive URL contains whitespace or control characters".to_string());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| format!("archive URL must use https:// (got '{url}')"))?;
    let before_frag = rest.split('#').next().unwrap_or(rest);
    let before_query = before_frag.split('?').next().unwrap_or(before_frag);
    let authority = before_query.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err("archive URL has an empty host".to_string());
    }
    if authority.contains('@') {
        return Err("archive URL must not contain userinfo ('@')".to_string());
    }
    if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| "archive URL has an unclosed IPv6 host".to_string())?;
        let ipv6 = &authority[1..end];
        if ipv6.is_empty() || !ipv6.bytes().all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.') {
            return Err("archive URL has an invalid IPv6 host".to_string());
        }
        let after = &authority[end + 1..];
        if !after.is_empty() {
            let port = after
                .strip_prefix(':')
                .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| "archive URL has an invalid port".to_string())?;
            let _ = port.parse::<u16>().map_err(|_| "archive URL port out of range")?;
        }
        return Ok(authority[..=end].to_string());
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err(format!("archive URL has an invalid host '{host}'"));
    }
    if let Some(p) = port {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err() {
            return Err(format!("archive URL has an invalid port '{p}'"));
        }
    }
    Ok(host.to_string())
}

/// Validates an archive URL and returns the display host. Local `file://` or
/// absolute paths are allowed ONLY when `allow_local` is true (i.e. registry
/// was loaded from `BACKMUX_ACP_REGISTRY_FILE`).
pub fn validate_archive_url(url: &str, allow_local: bool) -> Result<String, String> {
    if allow_local && (url.starts_with("file://") || url.starts_with('/')) {
        if url.bytes().any(|b| b.is_ascii_control()) {
            return Err("local archive path contains control characters".to_string());
        }
        return Ok("local file".to_string());
    }
    parse_https_host(url)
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

fn fetch_url_text(url: &str) -> Result<(String, bool), String> {
    if let Some(local) = url.strip_prefix("file://") {
        let text = fs::read_to_string(local).map_err(|e| format!("cannot read {local}: {e}"))?;
        return Ok((text, false));
    }
    let is_https = url.starts_with("https://");
    if is_https {
        parse_https_host(url)?;
    }
    let mut curl = Command::new("curl");
    if is_https {
        curl.args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"]);
    }
    curl.args(["--max-time", "10", "-fsSL", "--", url])
        .stdin(Stdio::null());
    if let Ok(out) = curl.output() {
        if out.status.success() {
            let text = String::from_utf8(out.stdout)
                .map_err(|e| format!("registry response is not UTF-8: {e}"))?;
            return Ok((text, is_https));
        }
    }
    let mut wget = Command::new("wget");
    if is_https {
        wget.args(["--https-only", "--secure-protocol=TLSv1_2"]);
    }
    wget.args(["--timeout=10", "-qO-", "--", url])
        .stdin(Stdio::null());
    let out = wget
        .output()
        .map_err(|e| format!("cannot fetch ACP registry: {e}"))?;
    if !out.status.success() {
        return Err(format!("ACP registry fetch exited with {}", out.status));
    }
    let text = String::from_utf8(out.stdout)
        .map_err(|e| format!("registry response is not UTF-8: {e}"))?;
    Ok((text, is_https))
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
            if let Ok(mut reg) = parse_registry(&text) {
                reg.source_is_local_file = true;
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

    let url = url_override
        .filter(|u| !u.is_empty())
        .unwrap_or(DEFAULT_REGISTRY_URL);
    if let Ok((text, is_https)) = fetch_url_text(url) {
        if let Ok(reg) = parse_registry(&text) {
            if is_https {
                let _ = write_cache_atomic(&cpath, &text);
            }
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
