//! Native agent peer discovery combining linked-machine chat peers and live
//! terminal panes running recognized agent CLIs.
use crate::{
    agent_registry::AgentMatcher,
    api::{
        collaboration::chat_log::linked_peers,
        native::Runner,
        process::{ProcessScope, ProcessSummary},
    },
    util::sys::resolve_home_dir,
};
use serde_json::Value;
use std::path::Path;

fn detect_terminal_harness<'a>(matcher: &'a AgentMatcher, row: &ProcessSummary) -> Option<&'a str> {
    let foreground;
    let tokens = match row.argv.as_deref() {
        Some(argv) if row.shell.is_none() && !argv.is_empty() => argv,
        _ => {
            foreground = shlex::split(row.command.as_deref()?)?;
            &foreground
        }
    };
    let argv: Vec<&str> = tokens.iter().map(String::as_str).collect();
    matcher.identify(&argv)
}

pub(in crate::api) fn collect_peers(store: &Path, runner: &Runner<'_>) -> Vec<Value> {
    let mut peers = linked_peers(store);
    peers.retain(|p| {
        matches!(p["kind"].as_str(), Some("tty" | "acp"))
            && p["harness"].as_str().is_some_and(|h| !h.is_empty())
            && p["messaging"] == true
    });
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
        if peers.iter().any(|p| p["id"].as_str() == Some(&row.id)) {
            continue;
        }
        let Some(harness) = detect_terminal_harness(&matcher, &row) else {
            continue;
        };
        peers.push(serde_json::json!({
            "kind": "terminal",
            "address": row.name.as_deref().filter(|n| !n.is_empty()).unwrap_or(&row.id),
            "machine": "local",
            "local": true,
            "messaging": true,
            "status": "running",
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
    use serde_json::json;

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
    fn registry_matches_only_the_foreground_program() {
        let registry = serde_json::from_value(json!({
            "version": "test",
            "agents": [{
                "id": "fixture",
                "registry_id": "backmux-registry://native/fixture@latest",
                "name": "Fixture",
                "version": "latest",
                "bin": "fixture-runner",
                "argv": [],
                "provider_keys": [],
                "account_checks": [],
                "models": []
            }]
        }))
        .unwrap();
        let matcher = AgentMatcher::new(&registry, "");
        let row = summary(Some("fixture-runner"), Some(&["/tmp/fixture-runner"]));
        assert_eq!(detect_terminal_harness(&matcher, &row), Some("fixture"));
        let ignored = summary(
            Some("python3 -c 'print(1)' fixture-runner"),
            Some(&["python3", "-c", "print(1)", "fixture-runner"]),
        );
        assert_eq!(detect_terminal_harness(&matcher, &ignored), None);
    }
}
