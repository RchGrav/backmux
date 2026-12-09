//! Local installation detection for ACP registry agents.
//!
//! Checks `~/.cache/backmux/agents/<id>/<version>/`, legacy `<id>/acp-run`,
//! and `PATH`, classifying each registry agent as `Installed`, `Available`,
//! or `Unsupported` on the host platform.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::acp::harnesses::find_harness;
use crate::acp::registry::{
    agent_install_dir, agents_cache_root, load_registry, safe_relative_cmd, AcpRegistry,
    BinaryDist, PackageDist, Platform, RegistryAgent,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallSource {
    /// Installed by Backmux under `~/.cache/backmux/agents/<id>/<version>/`.
    Cache(PathBuf),
    /// Executable found on `PATH`.
    Path(PathBuf),
    /// Previously approved `npx` or `uvx` package.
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

pub fn package_argv(runner: &str, pkg: &PackageDist) -> Vec<String> {
    let mut argv = vec![runner.to_string()];
    if runner == "npx" {
        argv.push("-y".to_string());
    }
    argv.push(pkg.package.clone());
    argv.extend(pkg.args.iter().cloned());
    argv
}

/// Resolves an agent's local installation status on `platform`.
pub fn detect_agent(
    agent: &RegistryAgent,
    path_var: &str,
    home: &Path,
    platform: &Platform,
) -> AgentEntry {
    let platform_key = platform.key();
    let bin_dist = agent.distribution.binary.get(&platform_key);
    let install_dir = agent_install_dir(home, &agent.id, &agent.version);

    // 1. Installed in `~/.cache/backmux/agents/<id>/<version>/`.
    if let Some(bin) = bin_dist {
        if let Some(rel) = safe_relative_cmd(&bin.cmd) {
            let candidate = install_dir.join(rel);
            if is_executable(&candidate) {
                let mut argv = vec![candidate.to_string_lossy().into_owned()];
                argv.extend(bin.args.iter().cloned());
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::Cache(candidate),
                        argv,
                        env: env_vec(&bin.env),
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
            },
        };
    }
    if install_dir.join(".approved").is_file() {
        if let Some(pkg) = &agent.distribution.npx {
            if find_on_path(path_var, "npx").is_some() {
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::ApprovedPackage,
                        argv: package_argv("npx", pkg),
                        env: env_vec(&pkg.env),
                    },
                };
            }
        }
        if let Some(pkg) = &agent.distribution.uvx {
            if find_on_path(path_var, "uvx").is_some() {
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::ApprovedPackage,
                        argv: package_argv("uvx", pkg),
                        env: env_vec(&pkg.env),
                    },
                };
            }
        }
    }

    // 2. Legacy `~/.cache/backmux/agents/<id>/acp-run`.
    let legacy_run = agents_cache_root(home).join(&agent.id).join("acp-run");
    if is_executable(&legacy_run) {
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Installed {
                source: InstallSource::Cache(legacy_run.clone()),
                argv: vec![legacy_run.to_string_lossy().into_owned()],
                env: Vec::new(),
            },
        };
    }

    // 3. `PATH` lookup for binary `cmd` basename or `agent.id`.
    if let Some(bin) = bin_dist {
        if let Some(base) = Path::new(&bin.cmd).file_name().and_then(|s| s.to_str()) {
            if let Some(found) = find_on_path(path_var, base) {
                let mut argv = vec![found.to_string_lossy().into_owned()];
                argv.extend(bin.args.iter().cloned());
                return AgentEntry {
                    agent: agent.clone(),
                    availability: AgentAvailability::Installed {
                        source: InstallSource::Path(found),
                        argv,
                        env: env_vec(&bin.env),
                    },
                };
            }
        }
    }
    if let Some(found) = find_on_path(path_var, &agent.id) {
        let (argv, env) = if let Some(bin) = bin_dist {
            let mut a = vec![found.to_string_lossy().into_owned()];
            a.extend(bin.args.iter().cloned());
            (a, env_vec(&bin.env))
        } else if let Some(spec) = find_harness(&agent.id).filter(|s| s.command == agent.id) {
            let mut a = vec![found.to_string_lossy().into_owned()];
            a.extend(spec.acp_args.iter().map(|s| (*s).to_string()));
            (a, Vec::new())
        } else {
            (vec![found.to_string_lossy().into_owned()], Vec::new())
        };
        return AgentEntry {
            agent: agent.clone(),
            availability: AgentAvailability::Installed {
                source: InstallSource::Path(found),
                argv,
                env,
            },
        };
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

/// Resolves an installed registry agent's launch command and env, preferring
/// `~/.cache/backmux/agents/<id>/<version>/` over `PATH`.
pub fn resolve_installed_agent(
    id: &str,
    path_var: &str,
    home: &Path,
) -> Option<ResolvedAgentLaunch> {
    let reg = load_registry(home);
    let agent = reg.agents.iter().find(|a| a.id.eq_ignore_ascii_case(id))?;
    let entry = detect_agent(agent, path_var, home, &Platform::current());
    match entry.availability {
        AgentAvailability::Installed {
            source: InstallSource::Cache(_) | InstallSource::ApprovedPackage,
            argv,
            env,
        } => Some((argv, env)),
        AgentAvailability::Installed {
            source: InstallSource::Path(_),
            argv,
            env,
        } => {
            if let Some(spec) = find_harness(id) {
                if spec.command != id {
                    return None;
                }
            }
            Some((argv, env))
        }
        _ => None,
    }
}
