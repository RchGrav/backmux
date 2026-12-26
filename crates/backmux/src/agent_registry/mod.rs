//! Compact native agent registry and programmatic importer.
//!
//! Translates `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`
//! (overridable via `BACKMUX_AGENT_REGISTRY_URL` / `BACKMUX_AGENT_REGISTRY_FILE`)
//! into a Backmux Native Agent Manifest cached at
//! `~/.cache/backmux/agent-registry.json` (`0600`, 24h TTL). `-acp` adapter
//! packages and `--acp`/`acp` flags are stripped to real native CLIs while
//! preserving SVG watermark icon URLs.

pub mod accounts;
mod builtins;
mod icons;
mod matcher;

pub use accounts::{discover_access, discover_access_from_previews, AccessKind, AgentAccess};

pub use builtins::BuiltinHarness;
use builtins::curated_harnesses;
pub use icons::{embedded_harness_icon, harness_icon};
pub use matcher::{program_name, AgentMatcher};

#[cfg(feature = "http")]
use crate::util::sys::parse_https_host;
use crate::util::sys::resolve_home_dir;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
#[cfg(feature = "http")]
use std::fs::DirBuilder;
use std::fs;
#[cfg(feature = "http")]
use std::io::Write;
#[cfg(feature = "http")]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
#[cfg(feature = "http")]
use crate::AtomicU64;
#[cfg(feature = "http")]
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

pub const DEFAULT_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
pub const REGISTRY_CACHE_TTL: Duration = Duration::from_secs(86_400);
pub const ENV_REGISTRY_URL: &str = "BACKMUX_AGENT_REGISTRY_URL";
pub const ENV_REGISTRY_FILE: &str = "BACKMUX_AGENT_REGISTRY_FILE";
#[cfg(feature = "http")]
static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub fn all_harnesses() -> &'static [BuiltinHarness] {
    curated_harnesses()
}

pub fn find_harness(name: &str) -> Option<&'static BuiltinHarness> {
    let key = name.trim();
    let all = curated_harnesses();
    all.iter()
        .find(|h| !h.is_legacy() && matches_harness(h, key))
        .or_else(|| all.iter().find(|h| h.is_legacy() && matches_harness(h, key)))
}

fn matches_harness(h: &BuiltinHarness, key: &str) -> bool {
    h.id.eq_ignore_ascii_case(key)
        || h.registry_raw_id.eq_ignore_ascii_case(key)
        || h.bin.eq_ignore_ascii_case(key)
        || h.aliases.iter().any(|a| a.eq_ignore_ascii_case(key))
}

pub fn harness_label(id: &str) -> &str {
    if let Some(h) = find_harness(id) {
        return h.display_name;
    }
    let clean = strip_acp_suffix(id);
    if clean.is_empty() { id } else { clean }
}

pub fn compact_harness_label(id: &str) -> &str {
    if let Some(h) = find_harness(id) {
        return h.compact_name;
    }
    harness_label(id)
}

pub fn same_harness_or_id(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    let ba = find_harness(a).map_or_else(|| strip_acp_suffix(a), |h| h.legacy_of.unwrap_or(h.id));
    let bb = find_harness(b).map_or_else(|| strip_acp_suffix(b), |h| h.legacy_of.unwrap_or(h.id));
    ba.eq_ignore_ascii_case(bb)
}

pub fn is_permission_conflict_arg(spec: &BuiltinHarness, arg: &str) -> bool {
    spec.permission_conflict_flags.iter().any(|&flag| {
        arg == flag
            || (flag == "-a" && arg.starts_with("-a") && arg.len() > 2)
            || arg.strip_prefix(flag).is_some_and(|r| r.starts_with('='))
    })
}

pub fn strip_acp_suffix(id: &str) -> &str {
    id.strip_suffix("-acp")
        .or_else(|| id.strip_suffix("_acp"))
        .or_else(|| id.strip_suffix(" ACP"))
        .filter(|s| !s.is_empty())
        .unwrap_or(id)
}

pub fn safe_path_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 128
        && seg != "."
        && seg != ".."
        && !seg.starts_with('.')
        && !seg.contains(['/', '\\'])
        && !seg.bytes().any(|b| b.is_ascii_control())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAgent {
    pub id: String,
    pub registry_id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub bin: String,
    #[serde(default)]
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default)]
    pub provider_keys: Vec<String>,
    #[serde(default)]
    pub account_checks: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distribution: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAgentManifest {
    #[serde(default)]
    pub version: String,
    pub agents: Vec<NativeAgent>,
    #[serde(skip)]
    pub source_is_local_file: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedAgent {
    pub agent: NativeAgent,
    pub path: Option<PathBuf>,
}

impl DetectedAgent {
    pub fn is_installed(&self) -> bool {
        self.path.is_some()
    }
}

pub fn cache_path(home: &Path) -> PathBuf {
    home.join(".cache/backmux/agent-registry.json")
}

pub fn is_executable(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn find_on_path(path_var: &str, program: &str) -> Option<PathBuf> {
    if program.is_empty() || program.contains('/') {
        return None;
    }
    path_var
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| Path::new(d).join(program))
        .find(|p| is_executable(p))
}

pub fn builtin_manifest() -> NativeAgentManifest {
    let agents = curated_harnesses()
        .iter()
        .map(|h| {
            let distribution = serde_json::from_str::<serde_json::Value>(h.distribution_json)
                .ok()
                .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()));
            NativeAgent {
                id: h.id.to_string(),
                registry_id: format!("backmux-registry://native/{}@{}", h.id, h.version),
                name: h.display_name.to_string(),
                version: h.version.to_string(),
                description: if h.description.is_empty() {
                    format!("{} native CLI", h.display_name)
                } else {
                    h.description.to_string()
                },
                bin: h.bin.to_string(),
                argv: Vec::new(),
                icon: h.icon_url.map(str::to_string),
                provider_keys: h.secret_mappings.iter().map(|(k, _)| (*k).to_string()).collect(),
                account_checks: h.login_args.iter().map(|s| (*s).to_string()).collect(),
                models: h.default_models.iter().map(|m| (*m).to_string()).collect(),
                distribution,
            }
        })
        .collect();
    NativeAgentManifest { version: "curated-47".into(), agents, source_is_local_file: false }
}

fn bin_from_distribution(raw: &serde_json::Value) -> Option<String> {
    for kind in ["npx", "uvx"] {
        let Some(pkg) = raw["distribution"][kind]["package"].as_str() else {
            continue;
        };
        let without_scope = pkg.rsplit('/').next().unwrap_or(pkg);
        let without_ver = without_scope.split('@').next().unwrap_or(without_scope);
        let cleaned = strip_acp_suffix(without_ver.trim());
        if safe_path_segment(cleaned) && !cleaned.contains('/') {
            return Some(cleaned.to_string());
        }
    }
    None
}

/// Translates either an upstream `registry.json` (`acp`-era schema) or an already
/// imported `NativeAgentManifest` into a clean native manifest with `-acp` stripped.
pub fn import_registry_json(text: &str) -> Result<NativeAgentManifest, String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid agent registry JSON: {e}"))?;
    let version = v["version"].as_str().unwrap_or("1").to_string();
    let arr = v["agents"].as_array().ok_or("registry JSON missing agents array")?;
    let mut seen = HashSet::new();
    let mut agents = Vec::with_capacity(arr.len());
    for raw in arr {
        let raw_id = raw["id"].as_str().unwrap_or("").trim();
        if !safe_path_segment(raw_id) {
            continue;
        }
        let canon = find_harness(raw_id)
            .map(|h| h.id.to_string())
            .unwrap_or_else(|| strip_acp_suffix(raw_id).to_ascii_lowercase());
        if !safe_path_segment(&canon) || !seen.insert(canon.clone()) {
            continue;
        }
        let ver = raw["version"].as_str().filter(|s| safe_path_segment(s)).unwrap_or("latest");
        let builtin = find_harness(&canon);
        let name = builtin
            .map(|h| h.display_name.to_string())
            .unwrap_or_else(|| {
                strip_acp_suffix(raw["name"].as_str().unwrap_or(&canon)).trim().to_string()
            });
        let bin = raw["bin"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.contains('/'))
            .map(|s| s.to_string())
            .or_else(|| bin_from_distribution(raw))
            .or_else(|| builtin.map(|h| h.bin.to_string()))
            .unwrap_or_else(|| canon.clone());
        let argv = raw["argv"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|s| !matches!(*s, "--acp" | "acp"))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let provider_keys = builtin
            .map(|h| h.secret_mappings.iter().map(|(k, _)| (*k).to_string()).collect())
            .unwrap_or_default();
        let account_checks = builtin
            .map(|h| h.login_args.iter().map(|s| (*s).to_string()).collect())
            .unwrap_or_default();
        let models = builtin
            .map(|h| h.default_models.iter().map(|m| (*m).to_string()).collect())
            .unwrap_or_default();
        let icon = raw["icon"]
            .as_str()
            .map(str::to_string)
            .or_else(|| builtin.and_then(|h| h.icon_url.map(str::to_string)));
        let distribution = raw
            .get("distribution")
            .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
            .cloned()
            .or_else(|| {
                builtin
                    .and_then(|h| serde_json::from_str::<serde_json::Value>(h.distribution_json).ok())
                    .filter(|v| v.as_object().is_some_and(|o| !o.is_empty()))
            });
        agents.push(NativeAgent {
            id: canon.clone(),
            registry_id: format!("backmux-registry://native/{canon}@{ver}"),
            name,
            version: ver.to_string(),
            description: raw["description"].as_str().unwrap_or("").to_string(),
            bin,
            argv,
            icon,
            provider_keys,
            account_checks,
            models,
            distribution,
        });
    }
    if agents.is_empty() {
        return Err("registry JSON contained no valid agents".into());
    }
    Ok(NativeAgentManifest { version, agents, source_is_local_file: false })
}

#[cfg(feature = "http")]
pub(crate) fn write_cache_atomic(path: &Path, content: &str) -> Result<(), String> {
    if !path.is_absolute() {
        return Err(format!("refusing non-absolute cache path: {}", path.display()));
    }
    if let Some(parent) = path.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }
    let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|e| format!("cannot open cache tmp: {e}"))?;
    f.write_all(content.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            format!("cannot write cache: {e}")
        })?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("cannot replace cache: {e}")
    })
}

fn cache_is_fresh(path: &Path, ttl: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < ttl)
}

pub fn load_manifest_cached_only_with(home: &Path, file_override: Option<&Path>) -> NativeAgentManifest {
    if let Some(file) = file_override {
        if let Ok(text) = fs::read_to_string(file) {
            if let Ok(mut m) = import_registry_json(&text) {
                m.source_is_local_file = true;
                return m;
            }
        }
    }
    if home.is_absolute() {
        if let Ok(text) = fs::read_to_string(cache_path(home)) {
            if let Ok(m) = import_registry_json(&text) {
                return m;
            }
        }
    }
    builtin_manifest()
}

pub fn load_manifest_cached_only(home: &Path) -> NativeAgentManifest {
    let file = std::env::var_os(ENV_REGISTRY_FILE)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    load_manifest_cached_only_with(home, file.as_deref())
}

#[cfg(feature = "http")]
pub fn refresh_manifest(home: &Path) -> Result<NativeAgentManifest, String> {
    let url = std::env::var(ENV_REGISTRY_URL)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REGISTRY_URL.to_string());
    parse_https_host(&url)?;
    let opts = crate::http_client::RequestOpts {
        timeout: Duration::from_secs(12),
        max_bytes: 2 * 1024 * 1024,
        ..Default::default()
    };
    let text = crate::http_client::get_text(&url, &[], &[], &opts).map_err(|e| e.to_string())?;
    let manifest = import_registry_json(&text)?;
    if home.is_absolute() {
        if let Ok(serialized) = serde_json::to_string_pretty(&manifest) {
            let _ = write_cache_atomic(&cache_path(home), &serialized);
        }
    }
    Ok(manifest)
}

#[cfg(not(feature = "http"))]
pub fn refresh_manifest(_home: &Path) -> Result<NativeAgentManifest, String> {
    Err("Registry refresh is disabled in this build (no HTTP client).".into())
}

pub fn refresh_if_due(home: PathBuf) {
    if std::env::var_os(ENV_REGISTRY_FILE).is_some()
        || cache_is_fresh(&cache_path(&home), REGISTRY_CACHE_TTL)
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("registry-refresh".into())
        .spawn(move || {
            let _ = refresh_manifest(&home);
        });
}

pub fn detect_installed_agents(manifest: &NativeAgentManifest) -> Vec<DetectedAgent> {
    let path_var = std::env::var("PATH").unwrap_or_default();
    manifest
        .agents
        .iter()
        .cloned()
        .map(|agent| {
            let path = find_on_path(&path_var, &agent.bin);
            DetectedAgent { agent, path }
        })
        .collect()
}

pub fn detect_agent(id: &str) -> Option<DetectedAgent> {
    let home = resolve_home_dir().ok()?;
    let manifest = load_manifest_cached_only(&home);
    let path_var = std::env::var("PATH").unwrap_or_default();
    let agent = manifest
        .agents
        .into_iter()
        .find(|a| same_harness_or_id(&a.id, id))?;
    let path = find_on_path(&path_var, &agent.bin);
    Some(DetectedAgent { agent, path })
}

/// Checks whether a candidate executable/command matches a verified registry entry.
/// When `program` contains `'/'`, requires its canonical path to match the binary
/// resolved on `PATH` so an arbitrary `/tmp/spoof/<name>` binary cannot uncover Vault keys.
pub fn verify_registry_command(registry_id: &str, program: &str, manifest: &NativeAgentManifest) -> bool {
    let base = program.rsplit('/').next().unwrap_or(program);
    let Some(agent) = manifest.agents.iter().find(|a| {
        let matches_id = a.registry_id == registry_id
            || registry_id
                .strip_prefix("backmux-registry://native/")
                .and_then(|s| s.strip_suffix("@latest"))
                .is_some_and(|id| id == a.id);
        matches_id && a.bin.eq_ignore_ascii_case(base)
    }) else {
        return false;
    };
    if program.contains('/') {
        let path_var = std::env::var("PATH").unwrap_or_default();
        let Some(on_path) = find_on_path(&path_var, &agent.bin) else {
            return false;
        };
        let (Ok(canon_prog), Ok(canon_path)) = (fs::canonicalize(program), fs::canonicalize(on_path)) else {
            return false;
        };
        return canon_prog == canon_path;
    }
    true
}

pub fn remote_login_script(harness: &str) -> Option<String> {
    let spec = find_harness(harness)?;
    let name = spec.bin;
    let args = spec.login_args.join(" ");
    let mut paths = vec![format!("$HOME/.local/bin/{name}")];
    if name == "opencode" {
        paths.push(format!("$HOME/.opencode/bin/{name}"));
    }
    let paths = paths.join("\" \"");
    Some(format!(
        r#"for cli in "{paths}"; do
    if [ -x "$cli" ]; then exec "$cli" {args}; fi
done
if command -v {name} >/dev/null 2>&1; then exec {name} {args}; fi
echo 'backmux: {name} CLI is not installed on this machine; install it or pass a login command after --' >&2
exit 127"#
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importer_strips_acp_wrappers_and_emits_deterministic_ids() {
        let raw = r#"{
            "version": "1.0",
            "agents": [
                {"id": "claude-acp", "name": "Claude Agent ACP", "version": "0.115.1", "icon": "https://cdn.example.com/c.svg"},
                {"id": "codex-acp", "name": "Codex ACP", "version": "2.13.0"},
                {"id": "gemini", "name": "Gemini CLI", "version": "0.5.0", "argv": ["--acp", "--model", "gemini-2.5-pro"]},
                {"id": "registrybot", "distribution": {"npx": {"package": "@demo/childbot@1.0.0"}}},
                {"id": "uvbot", "distribution": {"uvx": {"package": "mytool-acp@2.0.0"}}}
            ]
        }"#;
        let m = import_registry_json(raw).unwrap();
        let claude = m.agents.iter().find(|a| a.id == "claude").unwrap();
        assert_eq!(claude.bin, "claude");
        assert_eq!(claude.registry_id, "backmux-registry://native/claude@0.115.1");
        assert!(claude.argv.is_empty());
        assert!(verify_registry_command(&claude.registry_id, "claude", &m));
        assert!(!verify_registry_command(&claude.registry_id, "/tmp/spoof/claude", &m));
        assert!(!verify_registry_command(&claude.registry_id, "/tmp/evil", &m));
        let tmp = tempfile::tempdir().unwrap();
        let spoof_dir = tmp.path().join("spoof");
        fs::create_dir_all(&spoof_dir).unwrap();
        let spoof_bin = spoof_dir.join("claude");
        fs::write(&spoof_bin, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&spoof_bin, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!verify_registry_command(
            &claude.registry_id,
            spoof_bin.to_str().unwrap(),
            &m
        ));
        let gemini = m.agents.iter().find(|a| a.id == "gemini").unwrap();
        assert_eq!(gemini.argv, vec!["--model", "gemini-2.5-pro"]);
        let rbot = m.agents.iter().find(|a| a.id == "registrybot").unwrap();
        assert_eq!(rbot.bin, "childbot");
        let ubot = m.agents.iter().find(|a| a.id == "uvbot").unwrap();
        assert_eq!(ubot.bin, "mytool");
    }
}
