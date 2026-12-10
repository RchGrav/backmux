//! `/agent [<harness> [-- <command> [<args>...]] | <id>]`: what to start or
//! attach, starting a broker (`backmux acp --serve`), and finding the
//! brokers that run.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::session::SessionTarget;
use super::setup::{
    detect_harnesses, is_valid_agent_id, save_setting, unset_setting, UiSettings, DEFAULT_AGENT_KEY,
};
use crate::acp::harnesses::{find_harness, same_harness_or_id};
use crate::acp::registry::{
    detect_registry_agents, load_registry_env_cancellable, Platform,
};
use crate::acp::sock::connect_unix_socket;

/// What `/agent` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentPlan {
    /// Open the interactive registry selector.
    Picker,
    /// Show, set, or clear `default-agent`.
    Default { value: Option<String> },
    /// Start a broker for `harness`, running `command` when one is given.
    Start {
        harness: String,
        command: Vec<String>,
        policy: Option<String>,
        no_sandbox: bool,
    },
    /// Attach to the broker that this ID or name names.
    Attach { target: String },
}

/// A broker's record, as `backmux inspect` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerRecord {
    pub id: String,
    pub harness: String,
    pub host: Option<String>,
    pub cwd: Option<String>,
}

pub const AGENT_USAGE: &str =
    "Usage: /agent [list | default [<id>|none] | [--policy <name>] [--no-sandbox] <harness> [-- <command> [<args>...]] | <id>]";

/// Chooses what `/agent ARGS` does. `running` holds the IDs of the brokers
/// that run; `registry_ids` holds the IDs known to the ACP registry.
pub fn plan(
    args: &[String],
    running: &[String],
    registry_ids: &[String],
) -> Result<AgentPlan, String> {
    let split = args.iter().position(|a| a == "--");
    let (raw_words, command) = match split {
        Some(at) => (&args[..at], args[at + 1..].to_vec()),
        None => (args, Vec::new()),
    };
    if raw_words.iter().any(|w| w == "-h" || w == "--help") {
        return Err(AGENT_USAGE.to_string());
    }
    let mut policy: Option<String> = None;
    let mut no_sandbox = false;
    let mut words: Vec<&String> = Vec::new();
    let mut idx = 0;
    while idx < raw_words.len() {
        let w = &raw_words[idx];
        if w == "--no-sandbox" {
            no_sandbox = true;
            idx += 1;
        } else if w == "--policy" {
            let Some(val) = raw_words.get(idx + 1).filter(|s| !s.is_empty()) else {
                return Err(AGENT_USAGE.to_string());
            };
            policy = Some(val.clone());
            idx += 2;
        } else if let Some(val) = w.strip_prefix("--policy=") {
            if val.is_empty() {
                return Err(AGENT_USAGE.to_string());
            }
            policy = Some(val.to_string());
            idx += 1;
        } else {
            words.push(w);
            idx += 1;
        }
    }
    if split.is_none()
        && policy.is_none()
        && !no_sandbox
        && words.first().map(|s| s.as_str()) == Some("default")
    {
        return match words.len() {
            1 => Ok(AgentPlan::Default { value: None }),
            2 => Ok(AgentPlan::Default { value: Some(words[1].clone()) }),
            _ => Err(AGENT_USAGE.to_string()),
        };
    }
    if words.len() > 1 {
        return Err(AGENT_USAGE.to_string());
    }
    let Some(name) = words.first() else {
        if split.is_some() || policy.is_some() || no_sandbox {
            return Err(AGENT_USAGE.to_string());
        }
        return match running {
            [one] => Ok(AgentPlan::Attach { target: one.clone() }),
            _ => Ok(AgentPlan::Picker),
        };
    };
    if split.is_none()
        && policy.is_none()
        && !no_sandbox
        && matches!(name.as_str(), "list" | "ls" | "pick")
    {
        return Ok(AgentPlan::Picker);
    }
    let known_registry = registry_ids.iter().any(|id| id.eq_ignore_ascii_case(name));
    if split.is_some()
        || policy.is_some()
        || no_sandbox
        || find_harness(name).is_some()
        || known_registry
    {
        if command.is_empty() && split.is_some() {
            return Err(AGENT_USAGE.to_string());
        }
        return Ok(AgentPlan::Start {
            harness: (*name).clone(),
            command,
            policy,
            no_sandbox,
        });
    }
    Ok(AgentPlan::Attach { target: (*name).clone() })
}

/// The first harness that is installed and that the broker can start.
pub fn first_installed_harness(home: &Path) -> Option<&'static str> {
    let path = std::env::var("PATH").unwrap_or_default();
    detect_harnesses(&path, home)
        .into_iter()
        .find(|h| h.found.is_some() && find_harness(h.name).is_some())
        .map(|h| h.name)
}

/// The IDs of the brokers whose socket in `<store>/console` accepts a
/// connection, sorted. A connection that sends nothing changes nothing.
pub fn running_brokers(store: &Path) -> Vec<String> {
    let Ok(dir) = std::fs::read_dir(store.join("console")) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = dir
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".acp.sock").map(str::to_string))
        .filter(|id| connect_unix_socket(&store.join("console").join(format!("{id}.acp.sock"))).is_ok())
        .collect();
    ids.sort();
    ids
}

/// Inspects candidate running brokers, keeping only those that are still live
/// ACP brokers. Brokers that ended or vanished between socket discovery and
/// Resolves running brokers in `store`, returning an error if the `backmux`
/// binary changed since this interface started (so reinstalls surface a clear
/// restart notice instead of silently emptying the broker list).
pub fn live_brokers(store: &Path, cwd: &Path) -> Result<Vec<BrokerRecord>, String> {
    check_self_binary_unchanged()?;
    Ok(live_brokers_from(&running_brokers(store), |id| inspect_broker(id, cwd)))
}

fn live_brokers_from<F>(ids: &[String], mut inspect: F) -> Vec<BrokerRecord>
where
    F: FnMut(&str) -> Result<BrokerRecord, String>,
{
    ids.iter().filter_map(|id| inspect(id).ok()).collect()
}

#[derive(Debug, Clone)]
struct StartupSelfBin {
    path: std::path::PathBuf,
    dev: u64,
    ino: u64,
    size: u64,
    ctime: i64,
    ctime_nsec: i64,
}

static STARTUP_SELF_BIN: std::sync::OnceLock<Option<StartupSelfBin>> = std::sync::OnceLock::new();

#[cfg(unix)]
fn stat_self_bin(path: &Path) -> Option<StartupSelfBin> {
    use std::os::unix::fs::MetadataExt;
    let md = std::fs::metadata(path).ok()?;
    Some(StartupSelfBin {
        path: path.to_path_buf(),
        dev: md.dev(),
        ino: md.ino(),
        size: md.size(),
        ctime: md.ctime(),
        ctime_nsec: md.ctime_nsec(),
    })
}

#[cfg(not(unix))]
fn stat_self_bin(_path: &Path) -> Option<StartupSelfBin> {
    None
}

pub(crate) fn capture_startup_self_bin() {
    let _ = STARTUP_SELF_BIN.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        stat_self_bin(&exe)
    });
}

fn check_self_binary_unchanged() -> Result<(), String> {
    capture_startup_self_bin();
    let Some(Some(orig)) = STARTUP_SELF_BIN.get() else {
        return Ok(());
    };
    let unchanged = stat_self_bin(&orig.path).is_some_and(|cur| {
        cur.dev == orig.dev
            && cur.ino == orig.ino
            && cur.size == orig.size
            && cur.ctime == orig.ctime
            && cur.ctime_nsec == orig.ctime_nsec
    });
    if !unchanged {
        return Err("the backmux binary changed since this interface started; restart it".to_string());
    }
    Ok(())
}

/// Shared exec-self helper for all interface child spawns: verifies that the
/// running `backmux` binary has not changed since startup before returning its path.
pub(crate) fn resolve_unchanged_self_exe() -> Result<std::path::PathBuf, String> {
    check_self_binary_unchanged()?;
    std::env::current_exe().map_err(|e| format!("cannot find backmux: {e}"))
}

/// Runs `backmux <args>` in `cwd` and returns its standard output, or the
/// first line of its standard error (or exit signal/code) on failure.
fn backmux_output(args: &[&str], cwd: &Path) -> Result<String, String> {
    let exe = resolve_unchanged_self_exe()?;
    let out = Command::new(exe)
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run backmux {}: {e}", args[0]))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let first = err.lines().next().unwrap_or("").trim();
    if !first.is_empty() {
        return Err(first.strip_prefix("backmux: error: ").unwrap_or(first).to_string());
    }
    #[cfg(unix)]
    if let Some(sig) = std::os::unix::process::ExitStatusExt::signal(&out.status) {
        return Err(format!("backmux {} was killed by signal {sig}", args[0]));
    }
    if let Some(code) = out.status.code() {
        return Err(format!("backmux {} exited with code {code}", args[0]));
    }
    Err(format!("backmux {} failed", args[0]))
}

/// Resolves `(policy_name, sandbox_mode)` for an interface-initiated agent
/// launch (`/agent` or `default-agent`): defaults to `default` policy (using
/// its `sandbox` and network settings) unless `--no-sandbox` or an explicit
/// `--policy` was requested.
pub(crate) fn resolve_launch_policy_and_sandbox(
    explicit_policy: Option<&str>,
    no_sandbox: bool,
) -> (Option<String>, Option<bool>) {
    if no_sandbox {
        return (explicit_policy.map(str::to_string), Some(false));
    }
    (Some(explicit_policy.unwrap_or("default").to_string()), None)
}

/// Starts a broker with `backmux acp --serve --role operator` and returns its record ID.
pub fn start_broker(
    harness: &str,
    command: &[String],
    cwd: &Path,
    policy: Option<&str>,
    sandbox_mode: Option<bool>,
) -> Result<String, String> {
    let mut args = vec!["acp", "--serve", "--role", "operator", "--agent", harness];
    if let Some(pol) = policy.filter(|s| !s.is_empty()) {
        args.push("--policy");
        args.push(pol);
    }
    match sandbox_mode {
        Some(true) => args.push("--sandbox"),
        Some(false) => args.push("--no-sandbox"),
        None => {}
    }
    if !command.is_empty() {
        args.push("--");
        args.extend(command.iter().map(String::as_str));
    }
    let out = backmux_output(&args, cwd)?;
    out.lines()
        .next()
        .map(|l| l.trim().to_string())
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "backmux acp --serve printed no ID".to_string())
}

/// Reads the record of `target` with `backmux inspect`; fails when it is
/// not a running ACP broker.
pub fn inspect_broker(target: &str, cwd: &Path) -> Result<BrokerRecord, String> {
    let json = backmux_output(&["inspect", target], cwd)
        .map_err(|e| format!("No harness or agent is named {target}: {e}"))?;
    let records: Value = serde_json::from_str(&json).map_err(|e| format!("cannot read backmux inspect: {e}"))?;
    let rec = &records[0];
    let record = broker_record(rec).ok_or_else(|| format!("{target} is not an ACP broker."))?;
    if rec["state"].as_str() != Some("running") {
        return Err(format!("Agent {target} is not running."));
    }
    Ok(record)
}

/// Handles `/agent default [<id>|none|clear]`.
pub fn handle_default_cmd(value: Option<&str>, settings: &UiSettings) -> Vec<TranscriptEntry> {
    match value {
        None => {
            let msg = match &settings.default_agent {
                Some(id) => format!("Default agent: {id}."),
                None => "No default agent is set. Run /agent default <id> to set one.".into(),
            };
            vec![TranscriptEntry::Notice(msg)]
        }
        Some("none" | "clear") => match unset_setting(DEFAULT_AGENT_KEY) {
            Ok(()) => vec![TranscriptEntry::Notice("Cleared default-agent.".into())],
            Err(e) => vec![TranscriptEntry::Notice(format!("Cannot clear default-agent: {e}"))],
        },
        Some(id) => {
            if !is_valid_agent_id(id) {
                return vec![TranscriptEntry::Notice(
                    "Invalid agent ID: use lowercase letters, digits, and hyphens (1-64 chars)."
                        .into(),
                )];
            }
            match save_setting(DEFAULT_AGENT_KEY, id) {
                Ok(()) => vec![TranscriptEntry::Notice(format!("Default agent set to {id}."))],
                Err(e) => vec![TranscriptEntry::Notice(format!("Cannot set default-agent: {e}"))],
            }
        }
    }
}

/// Resolves auto-start/auto-attach for `default_agent` in `cwd`: attaches to a
/// matching running broker in `cwd` if one exists, otherwise starts a new one.
/// Honors `cancel` so a cancelled startup never starts a broker.
/// Returns `(target, started, registry_changed)`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_default_start(
    store: &Path,
    home: &Path,
    cwd: &Path,
    agent_id: &str,
    client_name: String,
    desired_policy: Option<PolicyChoice>,
    cancel: &AtomicBool,
) -> Result<(SessionTarget, bool, bool), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let cwd_str = cwd.to_string_lossy().into_owned();
    if let Some(rec) = find_running_broker_for_agent(store, agent_id, cwd) {
        return Ok((
            SessionTarget {
                broker_id: rec.id,
                harness: rec.harness,
                machine: rec.host,
                cwd: cwd_str,
                want_control: false,
                client_name,
                desired_policy,
            },
            false,
            false,
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let path_var = std::env::var("PATH").unwrap_or_default();
    let reg = load_registry_env_cancellable(home, cancel);
    let entries = detect_registry_agents(&reg, &path_var, home, &Platform::current());
    let entry = entries
        .iter()
        .find(|e| e.agent.id.eq_ignore_ascii_case(agent_id))
        .or_else(|| entries.iter().find(|e| same_harness_or_id(&e.agent.id, agent_id)));
    let installed = match entry {
        Some(e) => e.is_installed(),
        None => find_harness(agent_id).is_some(),
    };
    let changed = entry.is_some_and(|e| e.registry_changed());
    if !installed {
        return Err(format!(
            "Default agent '{agent_id}' is not installed. Run /agent to install it."
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Agent startup cancelled.".to_string());
    }
    let (launch_pol, sb_mode) = resolve_launch_policy_and_sandbox(None, false);
    let started = start_broker(agent_id, &[], cwd, launch_pol.as_deref(), sb_mode)?;
    // Esc pressed while the broker was starting: end it rather than leave
    // an agent running that nobody asked for.
    if cancel.load(Ordering::Relaxed) {
        let _ = backmux_output(&["end", &started], cwd);
        return Err("Agent startup cancelled.".to_string());
    }
    Ok(started).map(|id| {
        (
            SessionTarget {
                broker_id: id,
                harness: agent_id.to_string(),
                machine: None,
                cwd: cwd_str,
                want_control: true,
                client_name,
                desired_policy,
            },
            true,
            changed,
        )
    })
}

/// Finds a running broker for `harness` in `cwd`, if any.
pub fn find_running_broker_for_agent(
    store: &Path,
    harness: &str,
    cwd: &Path,
) -> Option<BrokerRecord> {
    let want_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    for id in running_brokers(store) {
        let Ok(rec) = inspect_broker(&id, cwd) else {
            continue;
        };
        if !same_harness_or_id(&rec.harness, harness) {
            continue;
        }
        if let Some(ref rec_cwd) = rec.cwd {
            let got = std::fs::canonicalize(rec_cwd).unwrap_or_else(|_| Path::new(rec_cwd).to_path_buf());
            if got == want_cwd {
                return Some(rec);
            }
        }
    }
    None
}

/// The broker details in a record's `argv`, which runs
/// `backmux acp _serve [--agent H] [--host M] ... [-- COMMAND...]`.
fn broker_record(rec: &Value) -> Option<BrokerRecord> {
    let argv: Vec<&str> = rec["argv"].as_array()?.iter().filter_map(Value::as_str).collect();
    let at = argv.windows(2).position(|w| w == ["acp", "_serve"])? + 2;
    let rest = &argv[at..];
    let value = |flag: &str| {
        let opts_end = rest.iter().position(|a| *a == "--").unwrap_or(rest.len());
        rest[..opts_end].windows(2).find(|w| w[0] == flag).map(|w| w[1].to_string())
    };
    let program = rest
        .iter()
        .position(|a| *a == "--")
        .and_then(|i| rest.get(i + 1))
        .map(|p| p.rsplit('/').next().unwrap_or(p).to_string());
    let cwd = value("--cwd")
        .or_else(|| rec["working"].as_str().map(str::to_string))
        .or_else(|| rec["initial_launch"]["cwd"].as_str().map(str::to_string))
        .or_else(|| rec["observed"]["cwd"].as_str().map(str::to_string));
    Some(BrokerRecord {
        id: rec["id"].as_str()?.to_string(),
        harness: value("--agent").or(program).unwrap_or_else(|| "agent".to_string()),
        host: value("--host"),
        cwd,
    })
}

#[cfg(test)]
#[path = "agent_cmd_tests.rs"]
mod tests;
