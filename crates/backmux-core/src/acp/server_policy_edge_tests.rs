//! Edge-case broker policy tests: no-controller denial and `allow_all` revert
//! on controller detach.

use std::fs;
use std::io::Write;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::event_log::{segment_path, EventLog};
use crate::acp::policy::BrokerPolicy;
use crate::acp::server_fix_tests::{is_event, join};
use crate::acp::server_policy_tests::{perm_request, start_with_policy};
use crate::acp::server_tests::{temp_store, TestClient};

#[test]
fn ask_without_controller_denies_immediately_and_logs_no_controller() {
    let store = temp_store("pol-noctrl");
    let home = store.join("home");
    fs::create_dir_all(&home).unwrap();

    let (c2a_r, c2a_w) = crate::acp::server_tests::pipe_pair();
    let (a2c_r, mut a2c_w) = crate::acp::server_tests::pipe_pair();
    let (ans_tx, ans_rx) = mpsc::channel();
    let a2 = thread::spawn(move || {
        use std::io::{BufRead, BufReader};
        let mut reader = BufReader::new(c2a_r);
        let mut line = String::new();
        for _ in 0..2 {
            line.clear();
            reader.read_line(&mut line).unwrap();
            let m: Value = serde_json::from_str(line.trim()).unwrap();
            let r = if m["method"] == "initialize" {
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {"protocolVersion": 1, "agentCapabilities": {}}})
            } else {
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {"sessionId": "s-nc"}})
            };
            writeln!(a2c_w, "{r}").unwrap();
        }
        // The adapter requests permission before any client connects.
        writeln!(
            a2c_w,
            "{}",
            perm_request(
                402,
                "s-nc",
                Some("execute"),
                json!([
                    {"optionId": "ok", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                ])
            )
        )
        .unwrap();
        line.clear();
        if reader.read_line(&mut line).unwrap() > 0 {
            let resp: Value = serde_json::from_str(line.trim()).unwrap();
            let _ = ans_tx.send(resp["result"]["outcome"].clone());
        }
    });

    let masker = Arc::new(
        crate::vault::mask::SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap(),
    );
    let broker2 = crate::acp::server::spawn_broker_on_streams_with_policy(
        std::io::BufReader::new(a2c_r),
        c2a_w,
        store.join("console").join("pn2.acp.sock"),
        store.join("logs").join("pn2.acp"),
        masker,
        Some("/bin/backmux".into()),
        "pn2".into(),
        "/tmp".into(),
        BrokerPolicy::Ask,
        home.clone(),
    )
    .unwrap();

    let got = ans_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        got,
        json!({"outcome": "selected", "optionId": "no"}),
        "ask with no controller must deny immediately"
    );

    // The broker delivers the answer before it appends the audit event.
    // Join the writer before checking its final records.
    let seg1 = segment_path(&broker2.event_log_path, 1);
    broker2.shutdown_and_join().unwrap();
    a2.join().unwrap();
    let records = EventLog::read_from(&seg1, 0).unwrap();
    assert!(records
        .iter()
        .any(|r| r.msg["type"] == "permission_answered" && r.msg["decidedBy"] == "no_controller"));

    let _ = fs::remove_dir_all(&store);
}

#[test]
fn allow_all_reverts_to_launch_policy_when_controller_detaches() {
    let store = temp_store("pol-revert");
    let home = store.join("home");
    fs::create_dir_all(&home).unwrap();

    let (broker, agent, _) = start_with_policy(
        &store,
        &home,
        "pr1",
        "s-pr",
        BrokerPolicy::Ask,
        |_m, _w| {},
    );

    let mut c1 = TestClient::connect(&broker.socket_path);
    join(&mut c1, 1, "s-pr");
    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-pr");

    // Controller sets allow_all.
    c1.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "_backmux/set_policy", "params": {"mode": "allow_all"}}));
    let (_, r2) = c1.recv_until_id(2);
    assert_eq!(r2["result"]["mode"], "allow_all");

    // Controller disconnects -> broker reverts allow_all back to launch policy (`ask`).
    drop(c1);

    let mut saw_revert = false;
    for _ in 0..8 {
        let ev = obs.recv();
        if is_event(&ev, "policy_changed")
            && ev["params"]["event"]["mode"] == "ask"
            && ev["params"]["event"]["reason"] == "controller_detached"
        {
            saw_revert = true;
            break;
        }
    }
    assert!(saw_revert, "observer never received allow_all revert policy_changed event");

    // A new controller joining sees `ask`, NOT `allow_all`.
    let mut c2 = TestClient::connect(&broker.socket_path);
    let (_, j2) = join(&mut c2, 1, "s-pr");
    assert_eq!(j2["result"]["_meta"]["backmux"]["policyMode"], "ask");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}
