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
    agent_install_dir, agents_cache_root, load_registry, safe_path_segment, safe_relative_cmd,
    validate_registry_env, AcpRegistry, BinaryDist, PackageDist, Platform, RegistryAgent,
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
        matches!(self.availability, AgentAvailability::Installed { .. })
    }

    pub fn is_available(&self) -> bool {
        matches!(self.availability, AgentAvailability::Available(_))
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
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Installed {
                source: InstallSource::Cache(bin_path),
                argv: approved.argv,
                env: env_vec(&approved.env),
                registry_changed: changed,
            },
        };
    }

    // 1b. Binary present in cache without `.approved` (never applies registry args/env).
    if let Some(bin) = bin_dist {
        if let Some(rel) = safe_relative_cmd(&bin.cmd) {
            let candidate = install_dir.join(rel);
            if is_executable(&candidate) {
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::Cache(candidate.clone()),
                        argv: vec![candidate.to_string_lossy().into_owned()],
                        env: Vec::new(),
                        registry_changed: false,
                    },
                };
            }
        }
    }
    let versioned_run = install_dir.join("acp-run");
    if is_executable(&versioned_run) {
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Installed {
                source: InstallSource::Cache(versioned_run.clone()),
                argv: vec![versioned_run.to_string_lossy().into_owned()],
                env: Vec::new(),
                registry_changed: false,
            },
        };
    }

    // 1c. Pinned `npx`/`uvx` package with matching `.approved` record.
    if marker_path.is_file() {
        if let Some(pkg) = &agent.distribution.npx {
            if find_on_path(path_var, "npx").is_some()
                && package_marker_matches(&marker_path, ver, pkg)
            {
                if let Ok(argv) = package_argv("npx", pkg) {
                    return AgentEntry {
                        agent: agent.clone(),
                        availability: AgentAvailability::Installed {
                            source: InstallSource::ApprovedPackage,
                            argv,
                            env: env_vec(&pkg.env),
                            registry_changed: false,
                        },
                    };
                }
            }
        }
        if let Some(pkg) = &agent.distribution.uvx {
            if find_on_path(path_var, "uvx").is_some()
                && package_marker_matches(&marker_path, ver, pkg)
            {
                if let Ok(argv) = package_argv("uvx", pkg) {
                    return AgentEntry {
                        agent: agent.clone(),
                        availability: AgentAvailability::Installed {
                            source: InstallSource::ApprovedPackage,
                            argv,
                            env: env_vec(&pkg.env),
                            registry_changed: false,
                        },
                    };
                }
            }
        }
    }

    // 2. Legacy `~/.cache/backmux/agents/<id>/acp-run` (and `<harness.name>/acp-run`).
    let legacy_run = agents_cache_root(home).join(&agent.id).join("acp-run");
    if is_executable(&legacy_run) {
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Installed {
                source: InstallSource::Cache(legacy_run.clone()),
                argv: vec![legacy_run.to_string_lossy().into_owned()],
                env: Vec::new(),
                registry_changed: false,
            },
        };
    }
    if let Some(spec) = find_harness(&agent.id) {
        if !spec.name.eq_ignore_ascii_case(&agent.id) {
            let harness_legacy = agents_cache_root(home).join(spec.name).join("acp-run");
            if is_executable(&harness_legacy) {
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::Cache(harness_legacy.clone()),
                        argv: vec![harness_legacy.to_string_lossy().into_owned()],
                        env: Vec::new(),
                        registry_changed: false,
                    },
                };
            }
        }
    }

    // 3. `PATH` lookup ONLY for built-in native-ACP-CLI harnesses (not `npx`/`uvx`
    //    adapter wrappers, which require explicit install approval), using ONLY
    //    `find_harness`'s `acp_args` and NEVER registry `args` or `env`.
    if let Some(spec) = find_harness(&agent.id) {
        if spec.command != "npx" && spec.command != "uvx" {
            if let Some(found) = find_on_path(path_var, spec.command) {
                let mut argv = vec![found.to_string_lossy().into_owned()];
                argv.extend(spec.acp_args.iter().map(|s| (*s).to_string()));
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::Path(found),
                        argv,
                        env: Vec::new(),
                        registry_changed: false,
                    },
                };
            }
        }
    }

    // 4. Not installed: check installable methods on this platform.
    if let Some(bin) = bin_dist {
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Available(InstallMethod::Binary(bin.clone())),
        };
    }
    if let Some(pkg) = &agent.distribution.npx {
        if find_on_path(path_var, "npx").is_some() {
            return AgentEntry {
                agent: agent.clone(),
                availability: AgentAvailability::Available(InstallMethod::Npx(pkg.clone())),
            };
        }
    }
    if let Some(pkg) = &agent.distribution.uvx {
        if find_on_path(path_var, "uvx").is_some() {
            return AgentEntry {
                agent: agent.clone(),
                availability: AgentAvailability::Available(InstallMethod::Uvx(pkg.clone())),
            };
        }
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
        AgentAvailability::Installed { argv, env, .. } => Some((argv, env)),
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
    let reg = load_registry(home);
    resolve_installed_agent_in(&reg, id, path_var, home)
}
