//! Official ACP agent registry loader and 24-hour cache.
//!
//! Fetches `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`
//! (overridable via `BACKMUX_ACP_REGISTRY_URL` or local `BACKMUX_ACP_REGISTRY_FILE`),
//! caches HTTPS responses at `~/.cache/backmux/acp-registry.json` (`0600`) for
//! 24 hours, and falls back to the cached copy or built-in harnesses when offline.

use std::collections::BTreeMap;
use std::ffi::{CStr, OsStr};
use std::fs::{self, DirBuilder};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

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
    #[serde(default)]
    pub distribution: Distribution,
}

impl RegistryAgent {
    pub fn display_name(&self) -> &str {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            &self.id
        } else {
            trimmed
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

/// Resolves the user's absolute home directory using one shared rule matching
/// C `backmux_resolve_home`:
/// 1. When running as root under `sudo` (`geteuid() == 0` with valid
///    `SUDO_UID`/`SUDO_GID`/`SUDO_USER`), uses the invoking user's absolute home.
/// 2. Otherwise uses `HOME` when set (refusing empty or relative values).
/// 3. Falls back to `getpwuid_r(geteuid())` only when `HOME` is unset.
pub fn resolve_home_dir() -> Result<PathBuf, String> {
    if let Some(sudo_home) = sudo_invoking_home_dir() {
        return Ok(sudo_home);
    }
    let env_home = std::env::var_os("HOME");
    resolve_home_from(env_home.as_deref(), || passwd_home_for_uid(unsafe { libc::geteuid() }))
}

/// Pure testable implementation of [`resolve_home_dir`].
pub fn resolve_home_from(
    env_home: Option<&OsStr>,
    passwd_fallback: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    if let Some(raw) = env_home {
        if raw.is_empty() {
            return Err("HOME must not be empty.".into());
        }
        let p = PathBuf::from(raw);
        if !p.is_absolute() {
            return Err(format!("HOME must be an absolute path: {}", p.display()));
        }
        return Ok(p);
    }
    match passwd_fallback() {
        Some(p) if !p.as_os_str().is_empty() && p.is_absolute() => Ok(p),
        _ => Err("Cannot determine an absolute home directory (HOME is unset).".into()),
    }
}

fn sudo_invoking_home_dir() -> Option<PathBuf> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    let su = std::env::var("SUDO_UID").ok()?;
    let sg = std::env::var("SUDO_GID").ok()?;
    let sn = std::env::var("SUDO_USER").ok()?;
    if sn.is_empty() || sg.parse::<libc::gid_t>().is_err() {
        return None;
    }
    let uid = su.parse::<libc::uid_t>().ok()?;
    let pw_home = passwd_home_for_uid(uid)?;
    if pw_home.is_absolute() {
        Some(pw_home)
    } else {
        None
    }
}

fn passwd_home_for_uid(uid: libc::uid_t) -> Option<PathBuf> {
    let mut buf_len = match unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) } {
        n if n > 0 => n as usize,
        _ => 16_384,
    };
    for _ in 0..4 {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut buf = vec![0u8; buf_len];
        let mut res: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut res,
            )
        };
        if rc == libc::ERANGE {
            buf_len = buf_len.saturating_mul(2);
            continue;
        }
        if rc != 0 || res.is_null() {
            return None;
        }
        let pwd = unsafe { pwd.assume_init() };
        if pwd.pw_dir.is_null() {
            return None;
        }
        let bytes = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_bytes();
        if bytes.is_empty() {
            return None;
        }
        return Some(PathBuf::from(OsStr::from_bytes(bytes)));
    }
    None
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

/// Loads the ACP registry with explicit override file, URL, cache TTL, and cancel flag.
pub fn load_registry_cancellable(
    home: &Path,
    file_override: Option<&Path>,
    url_override: Option<&str>,
    ttl: Duration,
    cancel: &AtomicBool,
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

    let cpath = home.is_absolute().then(|| cache_path(home));
    if let Some(ref cp) = cpath {
        if cache_is_fresh(cp, ttl) {
            if let Ok(text) = fs::read_to_string(cp) {
                if let Ok(reg) = parse_registry(&text) {
                    return reg;
                }
            }
        }
    }

    let url = url_override
        .filter(|u| !u.is_empty())
        .unwrap_or(DEFAULT_REGISTRY_URL);
    if let Ok((text, is_https)) = fetch_url_text(url, cancel) {
        if let Ok(reg) = parse_registry(&text) {
            if is_https {
                if let Some(ref cp) = cpath {
                    let _ = write_cache_atomic(cp, &text);
                }
            }
            return reg;
        }
    }

    if let Some(ref cp) = cpath {
        if let Ok(text) = fs::read_to_string(cp) {
            if let Ok(reg) = parse_registry(&text) {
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
    let cancel = AtomicBool::new(false);
    load_registry_cancellable(home, file_override, url_override, ttl, &cancel)
}

/// Loads the ACP registry using environment overrides and the 24-hour cache.
pub fn load_registry(home: &Path) -> AcpRegistry {
    let cancel = AtomicBool::new(false);
    load_registry_env_cancellable(home, &cancel)
}

/// Loads the ACP registry from disk ONLY (never makes a network request):
/// uses `file_override` if provided and readable, else any existing cache file
/// at `~/.cache/backmux/acp-registry.json` regardless of age, else the built-in
/// fallback registry.
pub fn load_registry_cached_only_with(home: &Path, file_override: Option<&Path>) -> AcpRegistry {
    if let Some(file) = file_override {
        if let Ok(text) = fs::read_to_string(file) {
            if let Ok(mut reg) = parse_registry(&text) {
                reg.source_is_local_file = true;
                return reg;
            }
        }
        return builtin_fallback_registry();
    }
    if home.is_absolute() {
        let cpath = cache_path(home);
        if let Ok(text) = fs::read_to_string(&cpath) {
            if let Ok(reg) = parse_registry(&text) {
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
pub fn load_registry_env_cancellable(home: &Path, cancel: &AtomicBool) -> AcpRegistry {
    let file = std::env::var_os(ENV_REGISTRY_FILE)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let url = std::env::var(ENV_REGISTRY_URL).ok().filter(|v| !v.is_empty());
    load_registry_cancellable(home, file.as_deref(), url.as_deref(), REGISTRY_CACHE_TTL, cancel)
}
