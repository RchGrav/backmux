//! `/agent [<harness> [-- <command> [<args>...]] | <id>]`: what to start or
//! attach, starting a broker (`backmux acp --serve`), and finding the
//! brokers that run.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::Value;

use super::setup::detect_harnesses;
use crate::acp::harnesses::find_harness;
use crate::acp::sock::connect_unix_socket;

/// What `/agent` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentPlan {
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
}

pub const AGENT_USAGE: &str = "Usage: /agent [<harness> [-- <command> [<args>...]] | <id>]";

/// Chooses what `/agent ARGS` does. `running` holds the IDs of the brokers
/// that run; `installed` is the first installed harness the broker knows.
pub fn plan(args: &[String], running: &[String], installed: Option<&str>) -> Result<AgentPlan, String> {
    let split = args.iter().position(|a| a == "--");
    let (words, command) = match split {
        Some(at) => (&args[..at], args[at + 1..].to_vec()),
        None => (args, Vec::new()),
    };
    if words.iter().any(|w| w == "-h" || w == "--help") || words.len() > 1 {
        return Err(AGENT_USAGE.to_string());
    }
    let Some(name) = words.first() else {
        if split.is_some() {
            return Err(AGENT_USAGE.to_string());
        }
        return match (running, installed) {
            ([one], _) => Ok(AgentPlan::Attach { target: one.clone() }),
            ([], Some(h)) => Ok(AgentPlan::Start { harness: h.to_string(), command }),
            ([], None) => Err(
                "No agent harness was found on PATH or in ~/.cache/backmux/agents. \
                 Install one (claude, codex, gemini, agy, or opencode), then run /agent."
                    .to_string(),
            ),
            (many, _) => Err(format!(
                "Several agents are running: {}. Run /agent <id>.",
                many.join(", ")
            )),
        };
    };
    if split.is_some() || find_harness(name).is_some() {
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

/// Starts a broker with `backmux acp --serve` and returns its record ID.
pub fn start_broker(harness: &str, command: &[String], cwd: &Path) -> Result<String, String> {
    let mut args = vec!["acp", "--serve", "--agent", harness];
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
    Some(BrokerRecord {
        id: rec["id"].as_str()?.to_string(),
        harness: value("--agent").or(program).unwrap_or_else(|| "agent".to_string()),
        host: value("--host"),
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
    fn plans_start_attach_and_defaults() {
        let start = |h: &str, c: &str| Ok(AgentPlan::Start { harness: h.into(), command: words(c) });
        assert_eq!(plan(&words("claude"), &[], None), start("claude", ""));
        assert_eq!(plan(&words("fake -- python3 f.py"), &[], None), start("fake", "python3 f.py"));
        assert_eq!(plan(&words("ab12"), &[], None), Ok(AgentPlan::Attach { target: "ab12".into() }));
        assert_eq!(plan(&[], &["x1".into()], Some("codex")), Ok(AgentPlan::Attach { target: "x1".into() }));
        assert_eq!(plan(&[], &[], Some("codex")), start("codex", ""));
        assert!(plan(&[], &[], None).unwrap_err().contains("Install one"));
        assert!(plan(&[], &["a".into(), "b".into()], None).unwrap_err().contains("a, b"));
        assert_eq!(plan(&words("fake --"), &[], None), Err(AGENT_USAGE.into()));
        assert_eq!(plan(&words("a b"), &[], None), Err(AGENT_USAGE.into()));
    }

    #[test]
    fn reads_the_broker_from_a_record() {
        let rec = json!({"id": "abc", "argv": ["/bin/backmux", "acp", "_serve", "--agent", "fake", "--host", "pi", "--", "/x/fake.py", "--agent", "no"]});
        assert_eq!(
            broker_record(&rec),
            Some(BrokerRecord { id: "abc".into(), harness: "fake".into(), host: Some("pi".into()) })
        );
        let cmd_only = json!({"id": "d", "argv": ["backmux", "acp", "_serve", "--", "/x/fake.py"]});
        assert_eq!(broker_record(&cmd_only).unwrap().harness, "fake.py");
        assert_eq!(broker_record(&json!({"id": "e", "argv": ["/bin/sleep", "5"]})), None);
    }
}
