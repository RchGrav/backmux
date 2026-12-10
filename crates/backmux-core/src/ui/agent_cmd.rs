//! `/agent [<harness> [-- <command> [<args>...]] | <id>]`: what to start or
//! attach, starting a broker (`backmux acp --serve`), and finding the
//! brokers that run.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use super::commands::TranscriptEntry;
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
    Start { harness: String, command: Vec<String> },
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
    "Usage: /agent [list | default [<id>|none] | <harness> [-- <command> [<args>...]] | <id>]";

/// Chooses what `/agent ARGS` does. `running` holds the IDs of the brokers
/// that run; `registry_ids` holds the IDs known to the ACP registry.
pub fn plan(
    args: &[String],
    running: &[String],
    registry_ids: &[String],
) -> Result<AgentPlan, String> {
    let split = args.iter().position(|a| a == "--");
    let (words, command) = match split {
        Some(at) => (&args[..at], args[at + 1..].to_vec()),
        None => (args, Vec::new()),
    };
    if words.iter().any(|w| w == "-h" || w == "--help") {
        return Err(AGENT_USAGE.to_string());
    }
    if split.is_none() && words.first().map(String::as_str) == Some("default") {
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
        if split.is_some() {
            return Err(AGENT_USAGE.to_string());
        }
        return match running {
            [one] => Ok(AgentPlan::Attach { target: one.clone() }),
            _ => Ok(AgentPlan::Picker),
        };
    };
    if split.is_none() && matches!(name.as_str(), "list" | "ls" | "pick") {
        return Ok(AgentPlan::Picker);
    }
    let known_registry = registry_ids.iter().any(|id| id.eq_ignore_ascii_case(name));
    if split.is_some() || find_harness(name).is_some() || known_registry {
        if command.is_empty() && split.is_some() {
            return Err(AGENT_USAGE.to_string());
        }
        return Ok(AgentPlan::Start { harness: name.clone(), command });
    }
    Ok(AgentPlan::Attach { target: name.clone() })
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
/// inspection are dropped rather than reported as missing names.
pub fn live_brokers(store: &Path, cwd: &Path) -> Vec<BrokerRecord> {
    live_brokers_from(&running_brokers(store), |id| inspect_broker(id, cwd))
}

fn live_brokers_from<F>(ids: &[String], mut inspect: F) -> Vec<BrokerRecord>
where
    F: FnMut(&str) -> Result<BrokerRecord, String>,
{
    ids.iter().filter_map(|id| inspect(id).ok()).collect()
}

/// Runs `backmux <args>` in `cwd` and returns its standard output, or the
/// first line of its standard error on failure.
fn backmux_output(args: &[&str], cwd: &Path) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find backmux: {e}"))?;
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
    Err(first.strip_prefix("backmux: error: ").unwrap_or(first).to_string())
}

/// Starts a broker with `backmux acp --serve --role operator` and returns its record ID.
pub fn start_broker(harness: &str, command: &[String], cwd: &Path) -> Result<String, String> {
    let mut args = vec!["acp", "--serve", "--role", "operator", "--agent", harness];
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
pub fn resolve_default_start(
    store: &Path,
    home: &Path,
    cwd: &Path,
    agent_id: &str,
    client_name: String,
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
    let started = start_broker(agent_id, &[], cwd)?;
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
mod tests {
    use super::*;
    use serde_json::json;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn plans_start_attach_picker_and_default() {
        let start = |h: &str, c: &str| Ok(AgentPlan::Start { harness: h.into(), command: words(c) });
        let reg = vec!["my-agent".to_string()];
        assert_eq!(plan(&words("claude"), &[], &reg), start("claude", ""));
        assert_eq!(plan(&words("my-agent"), &[], &reg), start("my-agent", ""));
        assert_eq!(plan(&words("fake -- python3 f.py"), &[], &reg), start("fake", "python3 f.py"));
        assert_eq!(plan(&words("ab12"), &[], &reg), Ok(AgentPlan::Attach { target: "ab12".into() }));
        assert_eq!(plan(&[], &["x1".into()], &reg), Ok(AgentPlan::Attach { target: "x1".into() }));
        assert_eq!(plan(&[], &[], &reg), Ok(AgentPlan::Picker));
        assert_eq!(plan(&words("list"), &["x1".into()], &reg), Ok(AgentPlan::Picker));
        assert_eq!(plan(&words("default"), &[], &reg), Ok(AgentPlan::Default { value: None }));
        assert_eq!(
            plan(&words("default claude"), &[], &reg),
            Ok(AgentPlan::Default { value: Some("claude".into()) })
        );
        assert_eq!(plan(&words("fake --"), &[], &reg), Err(AGENT_USAGE.into()));
        assert_eq!(plan(&words("a b"), &[], &reg), Err(AGENT_USAGE.into()));
    }

    #[test]
    fn reads_the_broker_from_a_record() {
        let rec = json!({
            "id": "abc",
            "initial_launch": { "cwd": "/tmp/work" },
            "argv": ["/bin/backmux", "acp", "_serve", "--agent", "fake", "--host", "pi", "--", "/x/fake.py", "--agent", "no"]
        });
        assert_eq!(
            broker_record(&rec),
            Some(BrokerRecord {
                id: "abc".into(),
                harness: "fake".into(),
                host: Some("pi".into()),
                cwd: Some("/tmp/work".into()),
            })
        );
        let cmd_only = json!({"id": "d", "argv": ["backmux", "acp", "_serve", "--", "/x/fake.py"]});
        assert_eq!(broker_record(&cmd_only).unwrap().harness, "fake.py");
        assert_eq!(broker_record(&json!({"id": "e", "argv": ["/bin/sleep", "5"]})), None);
    }

    #[test]
    fn live_brokers_drops_vanished_and_keeps_running() {
        let ids = vec!["gone1".into(), "live1".into(), "stopped2".into()];
        let live = live_brokers_from(&ids, |id| match id {
            "live1" => Ok(BrokerRecord {
                id: "live1".into(),
                harness: "fake".into(),
                host: None,
                cwd: Some("/tmp".into()),
            }),
            "stopped2" => Err("Agent stopped2 is not running.".into()),
            _ => Err(format!("No harness or agent is named {id}: no process matches '{id}'")),
        });
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].id, "live1");

        // When every candidate has vanished, live_brokers_from yields empty so
        // bare `/agent` falls through to the picker instead of printing an error.
        let none = live_brokers_from(&["gone1".into()], |_| Err("no process matches".into()));
        assert!(none.is_empty());
    }
}
