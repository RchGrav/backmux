//! Unit tests for MCP discovery, call filtering, and delegation validation.

use super::handle_delegate;
use crate::api::CallerScope;
use crate::mcp::registry::McpError;
use crate::vault::mask::SecretMasker;

#[test]
fn backmux_call_allows_standard_control_commands_and_blocks_interactive_ones() {
    let cfg = crate::api::Config {
        verbs: [
            "list", "screenshot", "run", "detach", "send", "end", "stop", "models", "provider",
            "bmux", "config", "acp", "shell", "attach", "secret", "connect",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        ..Default::default()
    };
    let allowed = [
        vec!["screenshot", "pane1"],
        vec!["screenshot", "--mux", "--image", "-"],
        vec!["send", "pane1", "hello"],
        vec!["send", "--mux", "--mouse", "click,1,2"],
        vec!["run", "sh", "-c", "id"],
        vec!["detach", "sh"],
        vec!["end", "pane1"],
        vec!["stop", "pane1"],
        vec!["models", "--provider", "openrouter"],
        vec!["provider", "list"],
        vec!["bmux", "remote.list"],
        vec!["config", "get", "default-policy"],
        vec!["acp", "test", "codex-acp", "--offline"],
    ];
    for case in allowed {
        let args: Vec<String> = case.iter().map(|s| (*s).to_string()).collect();
        assert!(cfg.check(&args).is_ok(), "expected Ok for {case:?}");
    }
    let blocked = [
        vec!["shell"],
        vec!["attach", "pane1"],
        vec!["secret", "get", "demo"],
        vec!["connect", "box"],
        vec!["acp", "--attach", "abc123def456"],
    ];
    for case in blocked {
        let args: Vec<String> = case.iter().map(|s| (*s).to_string()).collect();
        let err = cfg.check(&args).unwrap_err();
        assert!(
            matches!(err, crate::api::Error::InvalidArg(_)),
            "expected InvalidArg for {case:?}, got {err:?}"
        );
    }
}

#[test]
fn backmux_delegate_rejects_unknown_harness() {
    let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
    let none = CallerScope::default();
    let err =
        handle_delegate("worker1", "hi", Some("sh"), "backmux", "s1", &masker, &none).unwrap_err();
    assert!(matches!(err, McpError::InvalidArg(_)));
    let err2 =
        handle_delegate("worker1", "hi", Some("-o"), "backmux", "s1", &masker, &none).unwrap_err();
    assert!(matches!(err2, McpError::InvalidArg(_)));
}
