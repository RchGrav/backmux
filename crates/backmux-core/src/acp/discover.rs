//! Local harness discovery and parallel ACP sign-in probing.
//!
//! Discovers the built-in harnesses (`claude`, `codex`, `agy`, `gemini`,
//! `opencode`) and installed ACP registry agents using ONLY local files and
//! cached registry metadata (never making network requests during discovery),
//! then probes runnable ACP adapters in parallel on background threads.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::acp::harnesses::{all_harnesses, find_harness, same_harness_or_id};
use crate::acp::probe::{
    check_probe_sandbox, probe_acp_command_with_sandbox, probe_timeout, sandbox_unavailable_hint,
    CancelPipe, ProbeSandbox, SignInState,
};
#[cfg(test)]
use crate::acp::registry::load_registry_cached_only_with;
use crate::acp::registry::{
    agents_cache_root, detect_registry_agents, find_harness_cli, find_on_path, is_executable,
    load_registry_cached_only, AgentAvailability, AgentEntry, InstallMethod, Platform,
    RegistryAgent,
};
use crate::vault::Vault;

/// One locally discovered agent harness and its ACP sign-in probe result.
#[derive(Clone, PartialEq, Eq)]
pub struct DiscoveredHarness {
    pub id: String,
    pub harness_name: String,
    pub display_name: String,
    pub cli_path: Option<PathBuf>,
    pub adapter_argv: Option<Vec<String>>,
    pub probe_env: Vec<(String, String)>,
    pub sign_in: SignInState,
    pub login_label: Option<String>,
    pub adapter_install: Option<(RegistryAgent, InstallMethod)>,
    pub allow_local_archive: bool,
}

impl fmt::Debug for DiscoveredHarness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let masked_env: Vec<(&str, &str)> = self
            .probe_env
            .iter()
            .map(|(k, _)| (k.as_str(), "[REDACTED]"))
            .collect();
        f.debug_struct("DiscoveredHarness")
            .field("id", &self.id)
            .field("harness_name", &self.harness_name)
            .field("display_name", &self.display_name)
            .field("cli_path", &self.cli_path)
            .field("adapter_argv", &self.adapter_argv)
            .field("probe_env", &masked_env)
            .field("sign_in", &self.sign_in)
            .field("login_label", &self.login_label)
            .field("adapter_install", &self.adapter_install)
            .field("allow_local_archive", &self.allow_local_archive)
            .finish()
    }
}

pub(super) fn is_package_runner_argv(argv: &[String]) -> bool {
    argv.first()
        .and_then(|p| Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|b| b == "npx" || b == "uvx")
}

/// Full result of first-run local harness discovery and ACP probing.
#[derive(Debug, Clone)]
pub struct DiscoveryReport {
    pub harnesses: Vec<DiscoveredHarness>,
    pub registry_entries: Vec<AgentEntry>,
    pub allow_local_archive: bool,
    pub sandbox_error: Option<String>,
}

type ProbeLaunch = (Vec<String>, Vec<(String, String)>);

struct ProbeCandidate {
    order: usize,
    harness: DiscoveredHarness,
    probe: Option<ProbeLaunch>,
}

pub(super) fn open_store_vault(store_dir: Option<&Path>) -> Option<Vault> {
    let vp = store_dir?.join("vault");
    if !vp.is_file() {
        return None;
    }
    Vault::open(&vp).ok()
}

/// Test-only unsandboxed discovery entry point.
#[cfg(test)]
#[allow(dead_code)]
pub fn discover_and_probe(
    home: &Path,
    path_var: &str,
    cwd: &Path,
    store_dir: Option<&Path>,
    cancel: &Arc<CancelPipe>,
) -> DiscoveryReport {
    let reg = load_registry_cached_only(home);
    discover_and_probe_in(reg, home, path_var, cwd, store_dir, None, cancel)
}

/// Discovery and probing with the default broker's sandbox configuration.
pub fn discover_and_probe_sandboxed(
    home: &Path,
    path_var: &str,
    cwd: &Path,
    store_dir: Option<&Path>,
    sandbox: Option<ProbeSandbox>,
    cancel: &Arc<CancelPipe>,
) -> DiscoveryReport {
    let reg = load_registry_cached_only(home);
    discover_and_probe_in(reg, home, path_var, cwd, store_dir, sandbox, cancel)
}

/// Test-only offline discovery entry point accepting an explicit registry file
/// path so tests do not mutate process-wide environment variables.
#[cfg(test)]
pub fn discover_and_probe_with(
    home: &Path,
    path_var: &str,
    cwd: &Path,
    registry_file: Option<&Path>,
    store_dir: Option<&Path>,
    cancel: &Arc<CancelPipe>,
) -> DiscoveryReport {
    let reg = load_registry_cached_only_with(home, registry_file);
    discover_and_probe_in(reg, home, path_var, cwd, store_dir, None, cancel)
}

fn compute_login_label(
    harness_name: &str,
    cli_path: Option<&Path>,
    adapter_argv: Option<&[String]>,
    sign_in: &SignInState,
    path_var: &str,
) -> Option<String> {
    if let SignInState::SignedOut { auth_methods } = sign_in {
        for m in auth_methods {
            if m.kind == "terminal" {
                let env_map: std::collections::BTreeMap<String, String> =
                    m.env.iter().cloned().collect();
                if crate::acp::registry::validate_registry_env(&env_map).is_ok() {
                    if let Some(argv) = adapter_argv.filter(|a| !a.is_empty()) {
                        let prog = Path::new(&argv[0]);
                        let bin = prog
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&argv[0]);
                        let mut parts = vec![bin.to_string()];
                        parts.extend(argv[1..].iter().cloned());
                        parts.extend(m.args.iter().cloned());
                        return Some(parts.join(" "));
                    }
                }
            }
        }
    }
    if let Some(spec) = find_harness(harness_name) {
        if cli_path.is_some() || find_on_path(path_var, spec.name).is_some() {
            return if spec.login_args.is_empty() {
                Some(spec.name.to_string())
            } else {
                Some(format!("{} {}", spec.name, spec.login_args.join(" ")))
            };
        }
    }
    None
}

fn discover_and_probe_in(
    reg: crate::acp::registry::AcpRegistry,
    home: &Path,
    path_var: &str,
    cwd: &Path,
    store_dir: Option<&Path>,
    sandbox: Option<ProbeSandbox>,
    cancel: &Arc<CancelPipe>,
) -> DiscoveryReport {
    let allow_local = reg.source_is_local_file;
    let entries = detect_registry_agents(&reg, path_var, home, &Platform::current());
    if cancel.is_cancelled() {
        return DiscoveryReport {
            harnesses: Vec::new(),
            registry_entries: entries,
            allow_local_archive: allow_local,
            sandbox_error: None,
        };
    }

    let vault = open_store_vault(store_dir);
    let mut candidates: Vec<ProbeCandidate> = Vec::new();
    let mut seen_ids: Vec<String> = Vec::new();

    for spec in all_harnesses() {
        let entry = entries
            .iter()
            .find(|e| e.agent.id.eq_ignore_ascii_case(spec.registry_id))
            .or_else(|| entries.iter().find(|e| same_harness_or_id(&e.agent.id, spec.name)));
        let cli_path = find_harness_cli(path_var, home, spec.name);
        let spec_env = spec.resolve_env(vault.as_ref());
        let order = candidates.len();

        if let Some(e) = entry {
            let display = spec.display_name.to_string();
            match &e.availability {
                AgentAvailability::Installed { argv, env, .. } => {
                    let mut full_env = env.clone();
                    full_env.extend(spec_env);
                    seen_ids.push(e.agent.id.clone());
                    let skip_probe = is_package_runner_argv(argv);
                    candidates.push(ProbeCandidate {
                        order,
                        harness: DiscoveredHarness {
                            id: e.agent.id.clone(),
                            harness_name: spec.name.to_string(),
                            display_name: display,
                            cli_path,
                            adapter_argv: Some(argv.clone()),
                            probe_env: full_env.clone(),
                            sign_in: if skip_probe {
                                SignInState::NeedsAdapter
                            } else {
                                SignInState::Unknown(String::new())
                            },
                            login_label: None,
                            adapter_install: None,
                            allow_local_archive: allow_local,
                        },
                        probe: (!skip_probe).then(|| (argv.clone(), full_env)),
                    });
                }
                AgentAvailability::InstalledNeedsAdapter { cli_path: cp, method } => {
                    seen_ids.push(e.agent.id.clone());
                    candidates.push(ProbeCandidate {
                        order,
                        harness: DiscoveredHarness {
                            id: e.agent.id.clone(),
                            harness_name: spec.name.to_string(),
                            display_name: display,
                            cli_path: Some(cp.clone()),
                            adapter_argv: None,
                            probe_env: spec_env,
                            sign_in: SignInState::NeedsAdapter,
                            login_label: None,
                            adapter_install: Some((e.agent.clone(), method.clone())),
                            allow_local_archive: allow_local,
                        },
                        probe: None,
                    });
                }
                _ if cli_path.is_some() => {
                    seen_ids.push(e.agent.id.clone());
                    candidates.push(ProbeCandidate {
                        order,
                        harness: DiscoveredHarness {
                            id: e.agent.id.clone(),
                            harness_name: spec.name.to_string(),
                            display_name: display,
                            cli_path,
                            adapter_argv: None,
                            probe_env: spec_env,
                            sign_in: SignInState::NeedsAdapter,
                            login_label: None,
                            adapter_install: None,
                            allow_local_archive: allow_local,
                        },
                        probe: None,
                    });
                }
                _ => {}
            }
            continue;
        }

        // Built-in harness not listed in the local/cached registry: check
        // cache acp-run or native-ACP CLI only (never unapproved PATH adapter
        // wrappers).
        let legacy = agents_cache_root(home).join(spec.name).join("acp-run");
        let runnable_argv = if is_executable(&legacy) {
            Some(vec![legacy.to_string_lossy().into_owned()])
        } else if spec.is_native_acp() {
            find_on_path(path_var, spec.command).map(|p| {
                let mut v = vec![p.to_string_lossy().into_owned()];
                v.extend(spec.acp_args.iter().map(|s| (*s).to_string()));
                v
            })
        } else {
            None
        };
        if let Some(argv) = runnable_argv {
            seen_ids.push(spec.registry_id.to_string());
            candidates.push(ProbeCandidate {
                order,
                harness: DiscoveredHarness {
                    id: spec.registry_id.to_string(),
                    harness_name: spec.name.to_string(),
                    display_name: spec.display_name.to_string(),
                    cli_path,
                    adapter_argv: Some(argv.clone()),
                    probe_env: spec_env.clone(),
                    sign_in: SignInState::Unknown(String::new()),
                    login_label: None,
                    adapter_install: None,
                    allow_local_archive: allow_local,
                },
                probe: Some((argv, spec_env)),
            });
        } else if let Some(cp) = cli_path {
            seen_ids.push(spec.registry_id.to_string());
            candidates.push(ProbeCandidate {
                order,
                harness: DiscoveredHarness {
                    id: spec.registry_id.to_string(),
                    harness_name: spec.name.to_string(),
                    display_name: spec.display_name.to_string(),
                    cli_path: Some(cp),
                    adapter_argv: None,
                    probe_env: spec_env,
                    sign_in: SignInState::NeedsAdapter,
                    login_label: None,
                    adapter_install: None,
                    allow_local_archive: allow_local,
                },
                probe: None,
            });
        }
    }

    for e in &entries {
        if seen_ids.iter().any(|s| same_harness_or_id(s, &e.agent.id)) {
            continue;
        }
        if let AgentAvailability::Installed { argv, env, .. } = &e.availability {
            let order = candidates.len();
            seen_ids.push(e.agent.id.clone());
            let skip_probe = is_package_runner_argv(argv);
            candidates.push(ProbeCandidate {
                order,
                harness: DiscoveredHarness {
                    id: e.agent.id.clone(),
                    harness_name: e.agent.id.clone(),
                    display_name: e.agent.display_name().to_string(),
                    cli_path: None,
                    adapter_argv: Some(argv.clone()),
                    probe_env: env.clone(),
                    sign_in: if skip_probe {
                        SignInState::NeedsAdapter
                    } else {
                        SignInState::Unknown(String::new())
                    },
                    login_label: None,
                    adapter_install: None,
                    allow_local_archive: allow_local,
                },
                probe: (!skip_probe).then(|| (argv.clone(), env.clone())),
            });
        }
    }

    let timeout = probe_timeout();
    let sandbox_ref = sandbox.as_ref();
    let needs_preflight = sandbox_ref.is_some()
        && (candidates.is_empty() || candidates.iter().any(|c| c.probe.is_none()));
    let preflight_err = if needs_preflight {
        sandbox_ref.and_then(|sb| check_probe_sandbox(cwd, sb).err())
    } else {
        None
    };
    // A registry can contain dozens of separate runtimes. Limit concurrent
    // processes and share the discovery deadline across all the workers.
    let deadline = Instant::now() + timeout;
    probe_candidates(&mut candidates, |cand| {
        if let Some((argv, env)) = &cand.probe {
            cand.harness.sign_in = match deadline.checked_duration_since(Instant::now()) {
                Some(left) if !cancel.is_cancelled() => probe_acp_command_with_sandbox(
                    argv, env, cwd, left, cancel, sandbox_ref,
                ),
                _ => SignInState::NotChecked,
            };
        } else if let Some(err_state) = &preflight_err {
            cand.harness.sign_in = err_state.clone();
        }
        cand.harness.login_label = compute_login_label(
            &cand.harness.harness_name,
            cand.harness.cli_path.as_deref(),
            cand.harness.adapter_argv.as_deref(),
            &cand.harness.sign_in,
            path_var,
        );
    });

    let mut ranked: Vec<_> = candidates.into_iter().map(|c| (c.order, c.harness)).collect();
    ranked.sort_by_key(|(order, h)| {
        let tier = match h.sign_in {
            SignInState::SignedIn | SignInState::NotRequired => 0u8,
            SignInState::SessionReady => 1u8,
            SignInState::NeedsAdapter | SignInState::NotChecked => 2u8,
            SignInState::SignedOut { .. } => 3u8,
            SignInState::SandboxUnavailable { .. } | SignInState::SandboxFailed(_) => 4u8,
            SignInState::TimedOut => 5u8,
            SignInState::Unknown(_) => 6u8,
        };
        (tier, *order)
    });

    let sandbox_error = preflight_err.as_ref().map(|st| match st {
        SignInState::SandboxUnavailable { reason, setup_cmd } => {
            sandbox_unavailable_hint(reason, setup_cmd)
        }
        SignInState::SandboxFailed(msg) => format!("sandbox failed: {msg}"),
        SignInState::Unknown(msg) => msg.clone(),
        _ => "sandbox unavailable".into(),
    });

    // The built-in inventory can locate installed CLIs but lacks platform
    // archives. Look up installation options when the user selects an agent.
    let fallback = reg.version == "fallback" && !allow_local;
    DiscoveryReport {
        harnesses: ranked.into_iter().map(|(_, h)| h).collect(),
        registry_entries: if fallback { Vec::new() } else { entries },
        allow_local_archive: allow_local,
        sandbox_error,
    }
}

const MAX_PROBES: usize = 4;

fn probe_candidates<T: Send>(items: &mut [T], probe: impl Fn(&mut T) + Sync) {
    let workers = items.len().min(MAX_PROBES);
    let remaining = Mutex::new(items.iter_mut());
    let run = || loop {
        let item = remaining.lock().unwrap_or_else(|e| e.into_inner()).next();
        let Some(item) = item else { break };
        probe(item);
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            // The discovery thread consumes the remaining jobs even if a
            // system thread limit prevents us from starting another worker.
            if std::thread::Builder::new().spawn_scoped(scope, run).is_err() {
                break;
            }
        }
        run();
    });
}

#[test]
fn large_registry_uses_bounded_workers_and_checks_each_candidate_once() {
    let mut checked = vec![None; 80];
    probe_candidates(&mut checked, |id| {
        assert!(id.replace(std::thread::current().id()).is_none());
    });
    let workers: std::collections::HashSet<_> = checked.into_iter().map(Option::unwrap).collect();
    assert!(workers.len() <= MAX_PROBES);
}
