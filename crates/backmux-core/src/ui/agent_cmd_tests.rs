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

#[test]
fn connection_connects_and_reports_early_broker_exit_immediately() {
    use crate::ui::agent_conn::{ConnEvent, Connection};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::process::Command;
    use std::time::{Duration, Instant};

    let wait_for = |conn: &Connection, want: &dyn Fn(&ConnEvent) -> bool| -> Vec<ConnEvent> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            seen.extend(conn.poll());
            if seen.iter().any(want) {
                return seen;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("event not seen: {seen:?}");
    };

    let dir = std::env::temp_dir().join(format!("bm-conn-early-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let console = dir.join("console");
    std::fs::create_dir_all(&console).unwrap();

    // 1. Socket appears after open -> connects and exchanges lines.
    let sock = console.join("ok1.acp.sock");
    let conn = Connection::open(sock.clone(), Duration::from_secs(5));
    std::thread::sleep(Duration::from_millis(80));
    let listener = UnixListener::bind(&sock).unwrap();
    let (server, _) = listener.accept().unwrap();
    let mut w = server.try_clone().unwrap();
    writeln!(w, "{{\"hello\":1}}").unwrap();
    let seen = wait_for(&conn, &|e| matches!(e, ConnEvent::Line(_)));
    assert_eq!(seen[0], ConnEvent::Connected);
    assert!(seen.contains(&ConnEvent::Line("{\"hello\":1}".to_string())));
    conn.send("ping".to_string());
    let mut got = String::new();
    BufReader::new(server).read_line(&mut got).unwrap();
    assert_eq!(got, "ping\n");
    drop(w);
    drop(conn);

    // 2. Broker killed by SIGKILL before creating socket -> reported immediately
    //    (well before the 60s connect timeout).
    let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let id = "deadbroker1";
    std::fs::write(
        dir.join(format!("{id}.json")),
        format!("{{\"id\":\"{id}\",\"pid\":{},\"state\":\"running\"}}\n", child.id()),
    )
    .unwrap();
    let start = Instant::now();
    let conn = Connection::open(console.join(format!("{id}.acp.sock")), Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(60));
    let _ = child.kill();
    let _ = child.wait();
    let seen = wait_for(&conn, &|e| matches!(e, ConnEvent::Closed(_)));
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "early broker exit took too long: {:?}",
        start.elapsed()
    );
    assert!(
        seen.iter().any(|e| matches!(e, ConnEvent::Closed(m) if m.contains("broker"))),
        "expected early broker exit message, got {seen:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
