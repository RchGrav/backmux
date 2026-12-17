//! Local installation detection for ACP registry agents.
//!
//! Checks `~/.cache/backmux/agents/<id>/<version>/` (reading pinned `.approved`
//! markers so live registry `args`/`env` changes never take effect unreviewed),
//! legacy `<id>/acp-run`, and `PATH` (only for built-in `find_harness` entries).

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::acp::harnesses::{find_harness, same_harness_or_id};
use crate::acp::registry::{
    agent_install_dir, agents_cache_root, load_registry, load_registry_cached_only,
    safe_path_segment, safe_relative_cmd, validate_registry_env, AcpRegistry, BinaryDist,
    PackageDist, Platform, RegistryAgent,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSource {
    /// Installed by Backmux under `~/.cache/backmux/agents/<id>/<version>/`.
    Cache(PathBuf),
    /// Executable found on `PATH` for a built-in `find_harness` entry.
    Path(PathBuf),
    /// Previously approved pinned `npx` or `uvx` package.
    ApprovedPackage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallMethod {
    Binary(BinaryDist),
    Npx(PackageDist),
    Uvx(PackageDist),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentAvailability {
    Installed {
        source: InstallSource,
        argv: Vec<String>,
        env: Vec<(String, String)>,
        /// True when the live registry changed `args` or `env` after approval.
        registry_changed: bool,
    },
    /// Built-in harness CLI is installed locally (`PATH` or cache), but its
    /// ACP adapter is not cached or approved yet and fetches on first use.
    InstalledNeedsAdapter {
        cli_path: PathBuf,
        method: InstallMethod,
    },
    Available(InstallMethod),
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEntry {
    pub agent: RegistryAgent,
    pub availability: AgentAvailability,
}

impl AgentEntry {
    pub fn is_installed(&self) -> bool {
        matches!(
            self.availability,
            AgentAvailability::Installed { .. } | AgentAvailability::InstalledNeedsAdapter { .. }
        )
    }

    pub fn is_runnable(&self) -> bool {
        matches!(self.availability, AgentAvailability::Installed { .. })
    }

    pub fn needs_adapter(&self) -> bool {
        matches!(
            self.availability,
            AgentAvailability::InstalledNeedsAdapter { .. }
        )
    }

    pub fn is_available(&self) -> bool {
        matches!(self.availability, AgentAvailability::Available(_))
    }

    /// Display name for UI lists: for an installed built-in harness, prefers
    /// the harness's well-known name (e.g. "Claude Code"); otherwise returns
    /// the registry entry's own display name.
    pub fn display_name(&self) -> &str {
        if self.is_installed() {
            if let Some(spec) = find_harness(&self.agent.id) {
                return spec.display_name;
            }
        }
        self.agent.display_name()
    }

    pub fn registry_changed(&self) -> bool {
        matches!(
            self.availability,
            AgentAvailability::Installed {
                registry_changed: true,
                ..
            }
        )
    }
}

/// Pinned approval record for `npx`/`uvx` at `<install_dir>/.approved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedMarker {
    pub package: String,
    pub version: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

/// Pinned approval record for a binary install at `<install_dir>/.approved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovedBinary {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub host: String,
    pub sha256: Option<String>,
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

pub fn env_vec(map: &BTreeMap<String, String>) -> Vec<(String, String)> {
    map.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
}

/// Matches exact semver: `^[0-9]+(\.[0-9]+)*(-[0-9A-Za-z.-]+)?$`.
/// Rejects ranges (`^`, `~`, `>`, `<`, `*`, `x`) and tags (`latest`, `next`).
pub fn is_exact_semver(v: &str) -> bool {
    if v.is_empty() {
        return false;
    }
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    if core.is_empty()
        || !core
            .split('.')
            .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    if let Some(p) = pre {
        if p.is_empty()
            || !p
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return false;
        }
    }
    true
}

/// True when `version` is an exact semver AND `package` specifies an exact
/// semver pin (e.g. `pkg@1.2.3`, `@scope/pkg@1.2.3-rc.1`, or `pkg==1.2.3`).
pub fn is_pinned_package(version: &str, package: &str) -> bool {
    if !is_exact_semver(version) || package.is_empty() || package.starts_with('-') {
        return false;
    }
    if let Some((_, ver)) = package.split_once("==") {
        return is_exact_semver(ver);
    }
    let search = package.strip_prefix('@').unwrap_or(package);
    if let Some((_, ver)) = search.rsplit_once('@') {
        return is_exact_semver(ver);
    }
    false
}

/// Builds argv for an `npx` or `uvx` package, rejecting leading `-` and
/// passing `--` before the package name.
pub fn package_argv(runner: &str, pkg: &PackageDist) -> Result<Vec<String>, String> {
    if pkg.package.is_empty() || pkg.package.starts_with('-') {
        return Err(format!("invalid {runner} package name: '{}'", pkg.package));
    }
    if pkg
        .package
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(format!("invalid {runner} package name: '{}'", pkg.package));
    }
    let mut argv = vec![runner.to_string()];
    if runner == "npx" {
        argv.push("-y".to_string());
    }
    argv.push("--".to_string());
    argv.push(pkg.package.clone());
    argv.extend(pkg.args.iter().cloned());
    Ok(argv)
}

fn package_marker_matches(marker_path: &Path, version: &str, pkg: &PackageDist) -> bool {
    if !is_pinned_package(version, &pkg.package) {
        return false;
    }
    if validate_registry_env(&pkg.env).is_err() {
        return false;
    }
    let Ok(text) = fs::read_to_string(marker_path) else {
        return false;
    };
    let Ok(saved) = serde_json::from_str::<ApprovedMarker>(&text) else {
        return false;
    };
    saved.package == pkg.package
        && saved.version == version
        && saved.args == pkg.args
        && saved.env == pkg.env
}

fn load_approved_binary(marker_path: &Path, install_dir: &Path) -> Option<ApprovedBinary> {
    let text = fs::read_to_string(marker_path).ok()?;
    let saved = serde_json::from_str::<ApprovedBinary>(&text).ok()?;
    let bin_path = Path::new(saved.argv.first()?);
    // The program must be inside the install folder: no `..` component, and
    // its real path (links resolved) under the folder's real path.
    if bin_path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    let real_bin = fs::canonicalize(bin_path).ok()?;
    let real_dir = fs::canonicalize(install_dir).ok()?;
    if !real_bin.starts_with(&real_dir) || !is_executable(&real_bin) {
        return None;
    }
    validate_registry_env(&saved.env).ok()?;
    Some(saved)
}

fn installed_entry(
    agent: &RegistryAgent,
    source: InstallSource,
    argv: Vec<String>,
    env: Vec<(String, String)>,
    registry_changed: bool,
) -> AgentEntry {
    AgentEntry {
        agent: agent.clone(),
        availability: AgentAvailability::Installed {
            source,
            argv,
            env,
            registry_changed,
        },
    }
}

/// Resolves an agent's local installation status on `platform`.
pub fn detect_agent(
    agent: &RegistryAgent,
    path_var: &str,
    home: &Path,
    platform: &Platform,
) -> AgentEntry {
    let ver = if agent.version.is_empty() {
        "latest"
    } else {
        agent.version.as_str()
    };
    if !safe_path_segment(&agent.id) || !safe_path_segment(ver) {
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Unsupported(
                "invalid agent id or version".to_string(),
            ),
        };
    }

    let platform_key = platform.key();
    let bin_dist = agent.distribution.binary.get(&platform_key);
    let install_dir = agent_install_dir(home, &agent.id, ver);
    let marker_path = install_dir.join(".approved");

    // 1a. Binary installed by Backmux with a pinned `.approved` record: ALWAYS
    //     launch ONLY the approved argv/env, never live registry args/env.
    if let Some(approved) = load_approved_binary(&marker_path, &install_dir) {
        let changed = bin_dist.is_some_and(|bin| {
            approved.argv.get(1..).unwrap_or(&[]) != bin.args.as_slice() || approved.env != bin.env
        });
        let bin_path = PathBuf::from(&approved.argv[0]);
        return installed_entry(
            agent,
            InstallSource::Cache(bin_path),
            approved.argv,
            env_vec(&approved.env),
            changed,
        );
    }

    // 1b. Binary present in cache without `.approved` (never applies registry args/env).
    if let Some(bin) = bin_dist {
        if let Some(rel) = safe_relative_cmd(&bin.cmd) {
            let candidate = install_dir.join(rel);
            if is_executable(&candidate) {
                let cmd = candidate.to_string_lossy().into_owned();
                return installed_entry(agent, InstallSource::Cache(candidate), vec![cmd], Vec::new(), false);
            }
        }
    }
    let versioned_run = install_dir.join("acp-run");
    if is_executable(&versioned_run) {
        let cmd = versioned_run.to_string_lossy().into_owned();
        return installed_entry(agent, InstallSource::Cache(versioned_run), vec![cmd], Vec::new(), false);
    }

    // 1c. Pinned `npx`/`uvx` package with matching `.approved` record.
    if marker_path.is_file() {
        for (runner, pkg_opt) in [("npx", &agent.distribution.npx), ("uvx", &agent.distribution.uvx)] {
            if let Some(pkg) = pkg_opt {
                if find_on_path(path_var, runner).is_some()
                    && package_marker_matches(&marker_path, ver, pkg)
                {
                    if let Ok(argv) = package_argv(runner, pkg) {
                        return installed_entry(
                            agent,
                            InstallSource::ApprovedPackage,
                            argv,
                            env_vec(&pkg.env),
                            false,
                        );
                    }
                }
            }
        }
    }

    // 2. Legacy `~/.cache/backmux/agents/<id>/acp-run` (and `<harness.name>/acp-run`).
    let legacy_run = agents_cache_root(home).join(&agent.id).join("acp-run");
    if is_executable(&legacy_run) {
        let cmd = legacy_run.to_string_lossy().into_owned();
        return installed_entry(agent, InstallSource::Cache(legacy_run), vec![cmd], Vec::new(), false);
    }
    if let Some(spec) = find_harness(&agent.id) {
        if !spec.name.eq_ignore_ascii_case(&agent.id) {
            let harness_legacy = agents_cache_root(home).join(spec.name).join("acp-run");
            if is_executable(&harness_legacy) {
                let cmd = harness_legacy.to_string_lossy().into_owned();
                return installed_entry(
                    agent,
                    InstallSource::Cache(harness_legacy),
                    vec![cmd],
                    Vec::new(),
                    false,
                );
            }
        }
    }

    // 3. `PATH` lookup ONLY for built-in native-ACP CLIs (`agy`, `opencode`,
    //    `gemini`), NEVER using registry `args`/`env` and NEVER bypassing
    //    `.approved` for external adapter wrappers.
    if let Some(spec) = find_harness(&agent.id) {
        if spec.is_native_acp() {
            if let Some(found) = find_on_path(path_var, spec.command) {
                let mut argv = vec![found.to_string_lossy().into_owned()];
                argv.extend(spec.acp_args.iter().map(|s| (*s).to_string()));
                return installed_entry(agent, InstallSource::Path(found), argv, Vec::new(), false);
            }
        }
    }

    // 4. Not directly runnable: check installable methods on this platform.
    let install_method = bin_dist.cloned().map(InstallMethod::Binary)
        .or_else(|| {
            let pkg = agent.distribution.npx.as_ref()?;
            find_on_path(path_var, "npx").map(|_| InstallMethod::Npx(pkg.clone()))
        })
        .or_else(|| {
            let pkg = agent.distribution.uvx.as_ref()?;
            find_on_path(path_var, "uvx").map(|_| InstallMethod::Uvx(pkg.clone()))
        });

    if let Some(method) = install_method {
        if let Some(spec) = find_harness(&agent.id) {
            if !spec.is_native_acp() {
                if let Some(cli_path) = find_harness_cli(path_var, home, spec.name) {
                    return AgentEntry {
                        agent: agent.clone(),
                        availability: AgentAvailability::InstalledNeedsAdapter { cli_path, method },
                    };
                }
            }
        }
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Available(method),
        };
    }
    let reason = match (&agent.distribution.npx, &agent.distribution.uvx) {
        (Some(_), Some(_)) => "requires npx or uvx".to_string(),
        (Some(_), None) => "requires npx".to_string(),
        (None, Some(_)) => "requires uvx".to_string(),
        (None, None) => format!("no binary for {platform_key}"),
    };
    AgentEntry {
        agent: agent.clone(),
        availability: AgentAvailability::Unsupported(reason),
    }
}

/// Finds a harness CLI binary on `PATH` or under `~/.cache/backmux/agents/<name>/`.
pub fn find_harness_cli(path_var: &str, home: &Path, program: &str) -> Option<PathBuf> {
    if let Some(found) = find_on_path(path_var, program) {
        return Some(found);
    }
    let dir = agents_cache_root(home).join(program);
    [dir.join("node_modules/.bin").join(program), dir.join(program)]
        .into_iter()
        .find(|p| is_executable(p))
}

/// Detects installation status for every agent in `reg`.
pub fn detect_registry_agents(
    reg: &AcpRegistry,
    path_var: &str,
    home: &Path,
    platform: &Platform,
) -> Vec<AgentEntry> {
    reg.agents
        .iter()
        .map(|a| detect_agent(a, path_var, home, platform))
        .collect()
}

/// Resolved launch `(argv, env)` for an installed registry agent.
pub type ResolvedAgentLaunch = (Vec<String>, Vec<(String, String)>);

/// Resolves an installed agent in `reg` by exact ID or matching built-in harness.
pub(crate) fn resolve_installed_agent_in(
    reg: &AcpRegistry,
    id: &str,
    path_var: &str,
    home: &Path,
) -> Option<ResolvedAgentLaunch> {
    let agent = reg
        .agents
        .iter()
        .find(|a| a.id.eq_ignore_ascii_case(id))
        .or_else(|| reg.agents.iter().find(|a| same_harness_or_id(&a.id, id)))?;
    let entry = detect_agent(agent, path_var, home, &Platform::current());
    match entry.availability {
        AgentAvailability::Installed { source, mut argv, env, .. } => {
            if source == InstallSource::ApprovedPackage && argv.first().is_some_and(|p| p == "npx") {
                let cache = home.join(".cache/backmux/eval").join(&agent.id);
                // Keep the approved npx launch if the local package is absent.
                let _ = super::prepared::resolve_package(&agent.id, &cache, &cache, &mut argv);
            }
            Some((argv, env))
        },
        _ => None,
    }
}

/// Resolves an installed registry agent's launch command and env, preferring
/// `~/.cache/backmux/agents/<id>/<version>/` (approved `.approved` record) over `PATH`.
pub fn resolve_installed_agent(
    id: &str,
    path_var: &str,
    home: &Path,
) -> Option<ResolvedAgentLaunch> {
    let cached = load_registry_cached_only(home);
    if let Some(found) = resolve_installed_agent_in(&cached, id, path_var, home) {
        return Some(found);
    }
    if find_harness(id).is_none() {
        let reg = load_registry(home);
        if let Some(found) = resolve_installed_agent_in(&reg, id, path_var, home) {
            return Some(found);
        }
    }
    let spec = find_harness(id)?;
    let legacy = agents_cache_root(home).join(spec.name).join("acp-run");
    if is_executable(&legacy) {
        return Some((vec![legacy.to_string_lossy().into_owned()], Vec::new()));
    }
    spec.adapter_bins
        .iter()
        .find_map(|b| find_on_path(path_var, b))
        .map(|p| (vec![p.to_string_lossy().into_owned()], Vec::new()))
}

/// Validates synchronously that a local agent `--agent <id>` can be launched
/// without a separate command override (no network calls).
pub fn validate_local_agent_launch(id: &str, path_var: &str, home: &Path) -> Result<(), String> {
    let reg = load_registry_cached_only(home);
    if resolve_installed_agent_in(&reg, id, path_var, home).is_some() {
        return Ok(());
    }
    if let Some(spec) = find_harness(id) {
        let legacy = agents_cache_root(home).join(spec.name).join("acp-run");
        let adapter_on_path = spec
            .adapter_bins
            .iter()
            .any(|b| find_on_path(path_var, b).is_some());
        let cmd_on_path = spec
            .argv()
            .first()
            .is_some_and(|c| find_on_path(path_var, c).is_some());
        if is_executable(&legacy) || adapter_on_path || cmd_on_path {
            return Ok(());
        }
        return Err(format!(
            "ACP adapter for '{}' is not installed on PATH; install it via /agent in backmux interface or pass -- <command>",
            spec.name
        ));
    }
    if reg.agents.iter().any(|a| a.id.eq_ignore_ascii_case(id)) {
        return Err(format!(
            "ACP adapter '{id}' is not installed; install it via /agent in backmux interface"
        ));
    }
    Err(format!(
        "unknown ACP agent '{id}'; install an adapter via /agent in backmux interface or pass -- <command>"
    ))
}
