//! Unit tests for `/agent` command planning, broker record parsing, and live broker filtering.

use super::*;
use serde_json::json;

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

#[test]
fn plans_start_attach_picker_and_default() {
    let start = |h: &str, c: &str, p: Option<&str>, ns: bool| {
        Ok(AgentPlan::Start {
            harness: h.into(),
            command: words(c),
            policy: p.map(String::from),
            no_sandbox: ns,
        })
    };
    let reg = vec!["my-agent".to_string()];
    assert_eq!(plan(&words("claude"), &[], &reg), start("claude", "", None, false));
    assert_eq!(plan(&words("my-agent"), &[], &reg), start("my-agent", "", None, false));
    assert_eq!(plan(&words("--policy strict claude"), &[], &reg), start("claude", "", Some("strict"), false));
    assert_eq!(plan(&words("--no-sandbox claude"), &[], &reg), start("claude", "", None, true));
    assert_eq!(plan(&words("fake --policy=default -- python3 f.py"), &[], &reg), start("fake", "python3 f.py", Some("default"), false));
    assert_eq!(plan(&words("fake -- python3 f.py"), &[], &reg), start("fake", "python3 f.py", None, false));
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
