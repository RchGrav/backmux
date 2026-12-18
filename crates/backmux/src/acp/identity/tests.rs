use super::*;
use serde_json::json;

fn matcher(extra: &str) -> AgentMatcher {
    let registry: AcpRegistry = serde_json::from_value(json!({
        "agents": [
            {"id":"demo-acp","distribution":{
                "binary":{(Platform::current().key()):{"archive":"unused","cmd":"./bin/robot"}},
                "npx":{"package":"@vendor/robot-cli@1.2.0"},
                "uvx":{"package":"robot-py==1.2.0"}
            }},
            {"id":"wrapped","distribution":{
                "binary":{(Platform::current().key()):{"archive":"unused","cmd":"node"}},
                "npx":{"package":"@other/cli@2.1.0"}
            }},
            {"id":"conflict","distribution":{"npx":{"package":"@team/robot-cli@1.0.0"}}}
        ]
    }))
    .unwrap();
    AgentMatcher::new(&registry, extra)
}

#[test]
fn local_registry_identifies_commands_and_versioned_packages() {
    let m = matcher("");
    for args in [
        vec!["/opt/bin/robot", "acp"],
        vec!["demo-acp"],
        vec!["/bin/sh", "/opt/robot"],
        vec!["npx", "-y", "--", "@vendor/robot-cli@1.4.5"],
        vec!["node", "/work/node_modules/@vendor/robot-cli/index.js"],
        vec!["uvx", "--", "robot-py==1.2.0"],
        vec!["/usr/bin/env", "X=y", "robot"],
        vec!["sh", "-lc", "exec robot"],
    ] {
        assert_eq!(m.identify(&args), Some("demo-acp"), "{args:?}");
        assert_eq!(m.label(&args, false), None, "{args:?}");
    }
    assert_eq!(
        m.identify(&["npx", "@team/robot-cli@1.0.0"]),
        Some("conflict")
    );
    assert_eq!(matcher("robot").label(&["robot"], false), Some("robot"));
}

#[test]
fn runners_arguments_and_ambiguous_basenames_are_not_harnesses() {
    let m = matcher("");
    for args in [
        vec!["node", "app.js", "robot"],
        vec!["python3", "-c", "robot"],
        vec!["node", "--eval", "codex"],
        vec!["python3", "-I", "-c", "foo=1", "robot"],
        vec!["npx", "--", "other", "robot"],
        vec!["echo", "codex"],
        vec!["python3", "/work/pi/foo.py"],
        vec!["node", "/work/@vendor/robot-cli/index.js"],
        vec!["cli"],
        vec!["robot-cli"],
        vec!["robot-worker"],
        vec!["sh", "-c", "echo robot"],
    ] {
        assert_eq!(m.identify(&args), None, "{args:?}");
    }
}

#[test]
fn builtins_and_configured_names_work_without_a_matching_registry_entry() {
    let m = matcher("mybot,another");
    assert_eq!(m.label(&["codex-x86_64-linux"], false), Some("codex"));
    assert_eq!(m.identify(&["codex-x86_64-linux"]), Some("codex-acp"));
    assert_eq!(
        m.label(&["node", "/opt/@github/copilot/cli.js"], false),
        Some("copilot")
    );
    assert_eq!(m.label(&["python3", "-m", "mybot"], false), Some("mybot"));
    assert_eq!(
        m.label(&["env", "VAR=1", "another-v1"], false),
        Some("another")
    );
    assert_eq!(
        program_name(&["node", "/opt/MyBot.js"]).as_deref(),
        Some("mybot")
    );
}
