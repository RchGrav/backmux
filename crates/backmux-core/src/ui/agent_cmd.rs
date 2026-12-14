//! `/agent [<harness> [-- <command> [<args>...]] | <id>]`: what to start or
//! attach, starting a broker (`backmux acp --serve`), and finding the
//! brokers that run.

use std::path::Path;

use serde_json::Value;

use super::commands::TranscriptEntry;
use super::setup::{
    detect_harnesses, is_valid_agent_id, save_setting, unset_setting, UiSettings, DEFAULT_AGENT_KEY,
};
use crate::acp::harnesses::find_harness;
use crate::acp::records::broker_record;
pub use crate::acp::{launch::start_broker,records::{live_brokers,running_brokers,BrokerRecord}};
pub(crate) use crate::executable::{backmux_output,resolve_unchanged_self_exe};
#[cfg(not(target_os = "linux"))]
pub(crate) use crate::executable::capture_startup_self_bin;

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

/// Reads the record of `target` with `backmux inspect`; fails when it is
/// not a running ACP broker.
pub fn inspect_broker(target: &str, cwd: &Path) -> Result<BrokerRecord, String> {
    let json = backmux_output(&["inspect", target], cwd)
        .map_err(|e| format!("Cannot find {target}. Use /agent list for harnesses or /resume for sessions. {e}"))?;
    let records: Value = serde_json::from_str(&json).map_err(|e| format!("cannot read backmux inspect: {e}"))?;
    let rec = &records[0];
    let record = broker_record(rec).ok_or_else(|| format!("{target} is not an ACP broker. Use /attach {target} for its console or /resume for agent sessions."))?;
    if rec["state"].as_str() != Some("running") {
        return Err(format!("Agent {target} is not running. Use /resume {target} in its folder."));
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
        Some(v) if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("clear") => {
            match unset_setting(DEFAULT_AGENT_KEY) {
                Ok(()) => vec![TranscriptEntry::Notice("Cleared default-agent.".into())],
                Err(e) => vec![TranscriptEntry::Notice(format!("Cannot clear default-agent: {e}"))],
            }
        }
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

#[cfg(test)]
#[path = "agent_cmd_tests.rs"]
mod tests;
