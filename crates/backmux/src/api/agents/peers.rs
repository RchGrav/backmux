//! Unified local agent peer inventory combining running ACP brokers and
//! live terminal panes running recognized agent harnesses.
use crate::{
    acp::{
        identity::AgentMatcher,
        queue,
        records::{broker_record, read_broker_record_json},
        registry::resolve_home_dir,
    },
    api::{
        native::Runner,
        process::{ProcessScope, ProcessSummary},
    },
};
use serde_json::{json, Value};
use std::path::Path;

fn detect_terminal_harness<'a>(matcher: &'a AgentMatcher, row: &ProcessSummary) -> Option<&'a str> {
    // A hosting shell keeps its launch argv while command follows the foreground job.
    let foreground;
    let tokens = match row.argv.as_deref() {
        Some(argv) if row.shell.is_none() && !argv.is_empty() => argv,
        _ => {
            foreground = shlex::split(row.command.as_deref()?)?;
            &foreground
        }
    };
    let argv = tokens.iter().map(String::as_str).collect::<Vec<_>>();
    matcher.harness(&argv)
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
            "mcp": crate::acp::server::mcp::status(store, id),
        }));
    }
    let Some(source) = runner.local_processes("") else {
        return peers;
    };
    let Ok(rows) = source.list(store, ProcessScope::User, false, None, None) else {
        return peers;
    };
    let matcher = resolve_home_dir()
        .map(|home| AgentMatcher::cached(&home))
        .unwrap_or_default();
    for row in rows {
        if row.state != "running" || row.r#type.as_deref() != Some("Terminal") {
            continue;
        }
        if broker_ids.iter().any(|b| b == &row.id) {
            continue;
        }
        let Some(harness) = detect_terminal_harness(&matcher, &row) else {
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
            assert_eq!(
                detect_terminal_harness(&AgentMatcher::default(), &row),
                expected,
                "{command}"
            );
        }
        row.command = None;
        assert_eq!(
            detect_terminal_harness(&AgentMatcher::default(), &row),
            None
        );
    }

    #[test]
    fn ignores_harness_names_in_script_arguments() {
        let row = summary(
            Some("python3 -c 'print(1)' codex"),
            Some(&["python3", "-c", "print(1)", "codex"]),
        );
        assert_eq!(
            detect_terminal_harness(&AgentMatcher::default(), &row),
            None
        );
    }

    #[test]
    fn registry_matches_only_the_foreground_program() {
        let registry = serde_json::from_value(json!({"agents":[{
            "id":"studio-acp","distribution":{"npx":{"package":"@studio/example@1.1.0"}}
        }]}))
        .unwrap();
        let matcher = AgentMatcher::new(&registry, "");
        let mut row = summary(Some("npx @studio/example@1.2.0"), Some(&["bash"]));
        row.shell = Some("bash".into());
        assert_eq!(detect_terminal_harness(&matcher, &row), Some("studio-acp"));
        row.command = Some("echo studio-acp".into());
        assert_eq!(detect_terminal_harness(&matcher, &row), None);
    }

    #[test]
    fn matches_direct_and_wrapped_executables() {
        assert_eq!(
            detect_terminal_harness(
                &AgentMatcher::default(),
                &summary(
                    Some("/usr/local/bin/claude --resume"),
                    Some(&["/usr/local/bin/claude", "--resume"]),
                )
            ),
            Some("claude")
        );
        assert_eq!(
            detect_terminal_harness(
                &AgentMatcher::default(),
                &summary(
                    Some("env FOO=1 opencode"),
                    Some(&["env", "FOO=1", "opencode"]),
                )
            ),
            Some("opencode")
        );
        assert_eq!(
            detect_terminal_harness(&AgentMatcher::default(), &summary(Some("codex"), None)),
            Some("codex")
        );
    }
}
