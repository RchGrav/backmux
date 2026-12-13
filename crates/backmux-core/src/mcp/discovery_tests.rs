//! Unit tests for MCP discovery, call filtering, and delegate sandbox enforcement.

use super::{build_delegate_launch_args, handle_delegate};
use crate::mcp::bridge::CallerSandboxPolicy;
use crate::mcp::registry::McpError;
use crate::vault::mask::SecretMasker;

#[test]
fn backmux_call_blocks_disallowed_subcommands_and_secret_flag() {
    let cfg = crate::mcp::McpServerConfig::default();
    let blocked = [
        vec!["secret", "rm", "demo"],
        vec!["secret", "get", "demo"],
        vec!["call", "--secret", "K=demo", "env"],
        vec!["run", "sh", "-c", "id"],
        vec!["detach", "sh"],
        vec!["send", "pane1", "rm -rf /"],
        vec!["end", "pane1"],
        vec!["stop", "pane1"],
        vec!["peek", "--secret=K=demo", "foo"],
    ];
    for case in blocked {
        let args: Vec<String> = case.iter().map(|s| (*s).to_string()).collect();
        let err = cfg.check(&args).unwrap_err();
        assert!(
            matches!(err, McpError::InvalidArg(_)),
            "expected InvalidArg for {case:?}, got {err:?}"
        );
    }
    assert!(cfg
        .check(&["peek".to_string(), "pane1".to_string()])
        .is_ok());
}

#[test]
fn backmux_delegate_rejects_unknown_harness_and_enforces_sandbox_policy() {
    let masker = SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap();
    let none = CallerSandboxPolicy::default();
    let err =
        handle_delegate("worker1", "hi", Some("sh"), "backmux", "s1", &masker, &none).unwrap_err();
    assert!(matches!(err, McpError::InvalidArg(_)));
    let err2 =
        handle_delegate("worker1", "hi", Some("-o"), "backmux", "s1", &masker, &none).unwrap_err();
    assert!(matches!(err2, McpError::InvalidArg(_)));

    let sb = CallerSandboxPolicy {
        sandboxed: true,
        operator: false,
        launch_policy_name: Some("default".into()),
        live_policy: None,
        cwd: None,
        delegated_ids: Default::default(),
    };
    assert_eq!(
        build_delegate_launch_args("w1", "claude", &sb),
        vec![
            "acp",
            "--serve",
            "--name",
            "w1",
            "--sandbox",
            "--policy",
            "default",
            "--agent",
            "claude"
        ]
    );

    let deny_spec =
        crate::acp::policy::parse_policy_text("noexec", "permission execute deny\n").unwrap();
    let deny_sb = CallerSandboxPolicy {
        sandboxed: true,
        operator: false,
        launch_policy_name: Some("noexec".into()),
        live_policy: Some(std::sync::Arc::new(std::sync::Mutex::new(
            crate::acp::policy::BrokerPolicy::Named(deny_spec),
        ))),
        cwd: None,
        delegated_ids: Default::default(),
    };
    let err3 = handle_delegate(
        "w2",
        "hi",
        Some("claude"),
        "backmux",
        "s1",
        &masker,
        &deny_sb,
    )
    .unwrap_err();
    assert!(
        err3.to_string()
            .contains("denied by this session's permission policy"),
        "{err3}"
    );
}
