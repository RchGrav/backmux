//! Unified local agent peer inventory combining running ACP brokers and
//! live terminal panes running recognized agent harnesses.
use crate::{
    acp::{
        queue,
        records::{broker_record, read_broker_record_json},
    },
    api::{
        native::Runner,
        process::{ProcessScope, ProcessSummary},
    },
};
use serde_json::{json, Value};
use std::path::Path;

const TERMINAL_HARNESSES: &[&str] = &[
    "claude",
    "codex",
    "agy",
    "antigravity",
    "pi",
    "hermes",
    "crush",
    "opencode",
    "gemini",
    "aider",
    "goose",
    "copilot",
];

const LAUNCH_WRAPPERS: &[&str] = &["env", "npx", "uvx", "pnpx", "bunx"];

fn basename(token: &str) -> &str {
    let trimmed = token.trim_matches(|c| c == '"' || c == '\'');
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

fn match_harness(token: &str) -> Option<&'static str> {
    let base = basename(token);
    TERMINAL_HARNESSES.iter().copied().find(|&h| h == base)
}

/// Infer a known agent harness only from the executable position (or the
/// direct target of a launch wrapper like `env`/`npx`/`uvx`), never from
/// arbitrary script arguments such as `python3 -c '...' codex`.
fn detect_terminal_harness(row: &ProcessSummary) -> Option<&'static str> {
    // A hosting shell keeps its launch argv while command follows the foreground job.
    let foreground;
    let tokens = match row.argv.as_deref() {
        Some(argv) if row.shell.is_none() && !argv.is_empty() => argv,
        _ => {
            foreground = shlex::split(row.command.as_deref()?)?;
            &foreground
        }
    };
    let first = tokens.first()?;
    if let Some(known) = match_harness(first) {
        return Some(known);
    }
    let wrapper = basename(first);
    if !LAUNCH_WRAPPERS.contains(&wrapper) {
        return None;
    }
    for arg in tokens.iter().skip(1) {
        if arg == "--" {
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        if wrapper == "env" && arg.contains('=') {
            continue;
        }
        return match_harness(arg);
    }
    None
}

pub(super) fn collect_peers(
    store: &Path,
    broker_ids: &[String],
    runner: &Runner<'_>,
) -> Vec<Value> {
    let mut peers = Vec::new();
    for id in broker_ids {
        let sock = store.join("console").join(format!("{id}.acp.sock"));
        let rec = read_broker_record_json(&sock).map(|(_, _, v)| v);
        let parsed = rec.as_ref().and_then(broker_record);
        let name = rec
            .as_ref()
            .and_then(|v| v["name"].as_str())
            .map(str::to_owned);
        let queue_depth = queue::read_queued_msgs(store, id).ok().map(|v| v.len());
        peers.push(json!({
            "kind": "broker",
            "endpoint": "acp_broker",
            "detection": "acp_broker",
            "inferred": false,
            "id": id,
            "name": name,
            "harness": parsed.as_ref().map(|b| b.harness.as_str()),
            "cwd": parsed.as_ref().and_then(|b| b.cwd.as_deref()),
            "host": parsed.as_ref().and_then(|b| b.host.as_deref()),
            "queue_depth": queue_depth,
        }));
    }
    let Some(source) = runner.local_processes("") else {
        return peers;
    };
    let Ok(rows) = source.list(store, ProcessScope::User, false, None, None) else {
        return peers;
    };
    for row in rows {
        if row.state != "running" || row.r#type.as_deref() != Some("Terminal") {
            continue;
        }
        if broker_ids.iter().any(|b| b == &row.id) {
            continue;
        }
        let Some(harness) = detect_terminal_harness(&row) else {
            continue;
        };
        peers.push(json!({
            "kind": "terminal",
            "endpoint": "terminal_pty",
            "detection": "executable_name",
            "inferred": true,
            "id": row.id,
            "name": row.name,
            "harness": harness,
            "command": row.command,
            "pid": row.pid,
        }));
    }
    peers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(command: Option<&str>, argv: Option<&[&str]>) -> ProcessSummary {
        ProcessSummary {
            id: "0123456789ab".into(),
            name: Some("worker".into()),
            r#type: Some("Terminal".into()),
            user: None,
            shell: None,
            command: command.map(str::to_owned),
            argv: argv.map(|v| v.iter().map(|s| (*s).to_owned()).collect()),
            pid: Some(1234),
            state: "running".into(),
            saved: Some(false),
        }
    }

    #[test]
    fn follows_the_foreground_job_of_a_hosting_shell() {
        let mut row = summary(None, Some(&["/bin/bash"]));
        row.shell = Some("bash".into());
        for (command, expected) in [
            ("codex --resume", Some("codex")),
            ("'/opt/Agent Tools/agy' --help", Some("agy")),
            ("env NAME='a b' opencode", Some("opencode")),
            ("python3 -c 'print(1)' codex", None),
            ("Unavailable", None),
            ("", None),
        ] {
            row.command = Some(command.to_owned());
            assert_eq!(detect_terminal_harness(&row), expected, "{command}");
        }
        row.command = None;
        assert_eq!(detect_terminal_harness(&row), None);
    }

    #[test]
    fn ignores_harness_names_in_script_arguments() {
        let row = summary(
            Some("python3 -c 'print(1)' codex"),
            Some(&["python3", "-c", "print(1)", "codex"]),
        );
        assert_eq!(detect_terminal_harness(&row), None);
    }

    #[test]
    fn matches_direct_and_wrapped_executables() {
        assert_eq!(
            detect_terminal_harness(&summary(
                Some("/usr/local/bin/claude --resume"),
                Some(&["/usr/local/bin/claude", "--resume"]),
            )),
            Some("claude")
        );
        assert_eq!(
            detect_terminal_harness(&summary(
                Some("env FOO=1 opencode"),
                Some(&["env", "FOO=1", "opencode"]),
            )),
            Some("opencode")
        );
        assert_eq!(
            detect_terminal_harness(&summary(Some("codex"), None)),
            Some("codex")
        );
    }
}
