//! Broker tests for permission policy evaluation, event logging, live
//! `_backmux/set_policy` switching, and pending permission resolution.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use serde_json::{json, Value};

use crate::acp::event_log::EventLog;
use crate::acp::policy::{parse_policy_text, policies_dir, BrokerPolicy};
use crate::acp::server::{spawn_broker_on_streams_with_policy, BrokerHandle};
use crate::acp::server_fix_tests::{is_event, join};
use crate::acp::server_tests::{pipe_pair, temp_store, PipeWriter, TestClient};
use crate::vault::mask::SecretMasker;

pub(crate) fn start_with_policy<F>(
    store: &Path,
    home: &Path,
    id: &str,
    sid: &'static str,
    policy: BrokerPolicy,
    sandboxed: bool,
    mut on_msg: F,
) -> (BrokerHandle, JoinHandle<()>, Arc<Mutex<Vec<Value>>>)
where
    F: FnMut(&Value, &mut PipeWriter) + Send + 'static,
{
    let (c2a_r, c2a_w) = pipe_pair();
    let (a2c_r, mut a2c_w) = pipe_pair();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_c = Arc::clone(&seen);
    let agent = thread::spawn(move || {
        let mut reader = BufReader::new(c2a_r);
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let msg: Value = serde_json::from_str(line.trim()).unwrap();
            seen_c.lock().unwrap().push(msg.clone());
            match msg["method"].as_str() {
                Some("initialize") => {
                    writeln!(
                        a2c_w,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": msg["id"], "result": {
                            "protocolVersion": 1, "agentCapabilities": {"loadSession": false}
                        }})
                    )
                    .unwrap();
                }
                Some("session/new") => {
                    writeln!(
                        a2c_w,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": msg["id"], "result": {"sessionId": sid}})
                    )
                    .unwrap();
                }
                _ => on_msg(&msg, &mut a2c_w),
            }
            line.clear();
        }
    });
    let masker = Arc::new(SecretMasker::from_pairs(std::iter::empty::<(&str, &str)>()).unwrap());
    let sock = store.join("console").join(format!("{id}.acp.sock"));
    let log = store.join("logs").join(format!("{id}.acp"));
    let broker = spawn_broker_on_streams_with_policy(
        BufReader::new(a2c_r),
        c2a_w,
        sock,
        log,
        masker,
        Some("/bin/backmux".to_string()),
        id.to_string(),
        "/tmp".to_string(),
        policy,
        home.to_path_buf(),
        sandboxed,
    )
    .unwrap();
    (broker, agent, seen)
}

pub(crate) fn perm_request(pid: i64, sid: &str, kind: Option<&str>, options: Value) -> Value {
    let mut tc = json!({"toolCallId": format!("tc-{pid}"), "title": format!("Tool {pid}")});
    if let Some(k) = kind {
        tc["kind"] = json!(k);
    }
    json!({
        "jsonrpc": "2.0",
        "id": pid,
        "method": "session/request_permission",
        "params": {
            "sessionId": sid,
            "toolCall": tc,
            "options": options
        }
    })
}

#[test]
fn named_policy_evaluates_allow_deny_ask_unknown_and_logs_all() {
    let store = temp_store("pol-eval");
    let home = store.join("home");
    fs::create_dir_all(&home).unwrap();

    let spec = parse_policy_text(
        "mixed",
        "permission read allow\n\
         permission execute deny\n\
         permission edit ask\n\
         permission other deny\n",
    )
    .unwrap();

    let answers: Arc<Mutex<Vec<(i64, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let answers_c = Arc::clone(&answers);
    let pending_prompt: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let pending_c = Arc::clone(&pending_prompt);

    let (broker, agent, _) = start_with_policy(
        &store,
        &home,
        "pe1",
        "s-pe",
        BrokerPolicy::Named(spec),
        true,
        move |m, w| {
            if m["method"] == "session/prompt" {
                *pending_c.lock().unwrap() = Some(m["id"].clone());
                // 1) read -> allow_once (preferred over allow_always)
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        101,
                        "s-pe",
                        Some("read"),
                        json!([
                            {"optionId": "always", "name": "Always", "kind": "allow_always"},
                            {"optionId": "once", "name": "Once", "kind": "allow_once"},
                        ])
                    )
                )
                .unwrap();
                // 2) read with ONLY allow_always -> NEVER auto-picks allow_always; falls back to Ask!
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        102,
                        "s-pe",
                        Some("read"),
                        json!([
                            {"optionId": "always-only", "name": "Always", "kind": "allow_always"},
                        ])
                    )
                )
                .unwrap();
                // 3) execute -> reject_once
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        103,
                        "s-pe",
                        Some("execute"),
                        json!([
                            {"optionId": "ok", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                        ])
                    )
                )
                .unwrap();
                // 4) missing/unrecognized kind -> other -> deny (no reject_once -> cancelled)
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        104,
                        "s-pe",
                        Some("mystery_kind"),
                        json!([{"optionId": "ok", "name": "Allow", "kind": "allow_once"}])
                    )
                )
                .unwrap();
                // 5) edit -> ask (reaches controller)
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        105,
                        "s-pe",
                        Some("edit"),
                        json!([
                            {"optionId": "ok-edit", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "no-edit", "name": "Reject", "kind": "reject_once"},
                        ])
                    )
                )
                .unwrap();
            } else if m.get("method").is_none() && m.get("id").is_some() {
                let id = m["id"].as_i64().unwrap();
                let outcome = m["result"]["outcome"].clone();
                answers_c.lock().unwrap().push((id, outcome));
                if id == 105 {
                    if let Some(pid) = pending_c.lock().unwrap().take() {
                        writeln!(
                            w,
                            "{}",
                            json!({"jsonrpc": "2.0", "id": pid, "result": {"stopReason": "end_turn"}})
                        )
                        .unwrap();
                    }
                }
            }
        },
    );

    let mut ctrl = TestClient::connect(&broker.socket_path);
    let (_, join_resp) = join(&mut ctrl, 1, "s-pe");
    assert_eq!(join_resp["result"]["_meta"]["backmux"]["policyMode"], "named");
    assert_eq!(join_resp["result"]["_meta"]["backmux"]["policyName"], "mixed");
    assert_eq!(join_resp["result"]["_meta"]["backmux"]["sandboxed"], true);

    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "session/prompt",
        "params": {"sessionId": "s-pe", "prompt": [{"type": "text", "text": "go"}]}
    }));

    // Controller receives request 102 (allow_always-only must ask, never auto-pick!) and 105 (edit).
    let mut events = Vec::new();
    let recv_perm = |c: &mut TestClient, evs: &mut Vec<Value>| loop {
        let m = c.recv();
        if m["method"] == "session/request_permission" {
            return m;
        }
        evs.push(m);
    };
    let req_102 = recv_perm(&mut ctrl, &mut events);
    assert_eq!(req_102["params"]["toolCall"]["toolCallId"], "tc-102");
    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": req_102["id"],
        "result": {"outcome": {"outcome": "selected", "optionId": "always-only"}}
    }));
    let edit_req = recv_perm(&mut ctrl, &mut events);
    assert_eq!(edit_req["params"]["toolCall"]["kind"], "edit");

    // Answer the `edit` permission interactively.
    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": edit_req["id"],
        "result": {"outcome": {"outcome": "selected", "optionId": "ok-edit"}}
    }));
    let (after, _) = ctrl.recv_until_id(2);
    events.extend(after);

    let got = answers.lock().unwrap().clone();
    assert_eq!(got.len(), 5);
    assert!(got.contains(&(101, json!({"outcome": "selected", "optionId": "once"}))));
    assert!(got.contains(&(102, json!({"outcome": "selected", "optionId": "always-only"}))));
    assert!(got.contains(&(103, json!({"outcome": "selected", "optionId": "no"}))));
    assert!(got.contains(&(104, json!({"outcome": "cancelled"}))));
    assert!(got.contains(&(105, json!({"outcome": "selected", "optionId": "ok-edit"}))));

    // Verify the .acp.1 event log has 3 policy answers (101, 103, 104) + 2 human answers (102, 105).
    let seg1: PathBuf = PathBuf::from(format!("{}.1", broker.event_log_path.display()));
    let records = EventLog::read_from(&seg1, 0).unwrap();
    let policy_events: Vec<&Value> = records
        .iter()
        .map(|r| &r.msg)
        .filter(|m| m["type"] == "permission_answered" && m["decidedBy"] == "policy")
        .collect();
    assert_eq!(policy_events.len(), 3);
    assert_eq!(policy_events[0]["policyName"], "mixed");
    assert_eq!(policy_events[0]["answeredByName"], "policy:mixed");
    assert!(policy_events[0]["answeredBy"].is_null());
    assert_eq!(policy_events[0]["toolKind"], "read");
    assert_eq!(policy_events[0]["decision"], "allow");
    assert_eq!(policy_events[1]["toolKind"], "execute");
    assert_eq!(policy_events[1]["decision"], "deny");
    assert_eq!(policy_events[2]["toolKind"], "other");
    assert_eq!(policy_events[2]["decision"], "deny");

    let client_events: Vec<&Value> = records
        .iter()
        .map(|r| &r.msg)
        .filter(|m| m["type"] == "permission_answered" && m["decidedBy"] == "client")
        .collect();
    assert_eq!(client_events.len(), 2);

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn set_policy_switches_live_rejects_invalid_and_resolves_pending() {
    let store = temp_store("pol-live");
    let home = store.join("home");
    let pdir = policies_dir(&home);
    fs::create_dir_all(&pdir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&pdir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let deny_path = pdir.join("denyexec.txt");
    fs::write(&deny_path, "permission execute deny\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&deny_path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    let answers: Arc<Mutex<Vec<(i64, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let answers_c = Arc::clone(&answers);
    let pending_prompt: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let pending_c = Arc::clone(&pending_prompt);

    let (broker, agent, _) = start_with_policy(
        &store,
        &home,
        "pl1",
        "s-pl",
        BrokerPolicy::Ask,
        false,
        move |m, w| {
            if m["method"] == "session/prompt" {
                *pending_c.lock().unwrap() = Some(m["id"].clone());
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        201,
                        "s-pl",
                        Some("execute"),
                        json!([
                            {"optionId": "allow-1", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "reject-1", "name": "Reject", "kind": "reject_once"},
                        ])
                    )
                )
                .unwrap();
            } else if m.get("method").is_none() && m.get("id").is_some() {
                let id = m["id"].as_i64().unwrap();
                answers_c
                    .lock()
                    .unwrap()
                    .push((id, m["result"]["outcome"].clone()));
                if let Some(pid) = pending_c.lock().unwrap().take() {
                    writeln!(
                        w,
                        "{}",
                        json!({"jsonrpc": "2.0", "id": pid, "result": {"stopReason": "end_turn"}})
                    )
                    .unwrap();
                }
            }
        },
    );

    let mut ctrl = TestClient::connect(&broker.socket_path);
    let (_, j1) = join(&mut ctrl, 1, "s-pl");
    assert_eq!(j1["result"]["_meta"]["backmux"]["policyMode"], "ask");

    let mut obs = TestClient::connect(&broker.socket_path);
    join(&mut obs, 1, "s-pl");

    // Observer cannot change policy.
    obs.send(&json!({"jsonrpc": "2.0", "id": 10, "method": "_backmux/set_policy", "params": {"mode": "allow_all"}}));
    let (_, obs_err) = obs.recv_until_id(10);
    assert_eq!(obs_err["error"]["code"], -31001);

    // Invalid/missing named policy rejected with -32602.
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 11, "method": "_backmux/set_policy", "params": {"mode": "named", "name": "missing"}}));
    let (_, missing_err) = ctrl.recv_until_id(11);
    assert_eq!(missing_err["error"]["code"], -32602);

    // Trigger a pending permission request while in `ask` mode.
    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": 12, "method": "session/prompt",
        "params": {"sessionId": "s-pl", "prompt": [{"type": "text", "text": "run"}]}
    }));
    loop {
        let m = ctrl.recv();
        if m["method"] == "session/request_permission" {
            break;
        }
    }

    // Switch live to `allow_all` -> immediately resolves pending request 201 as allow!
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 13, "method": "_backmux/set_policy", "params": {"mode": "allow_all"}}));
    let (during_switch, switch_resp) = ctrl.recv_until_id(13);
    assert_eq!(switch_resp["result"]["mode"], "allow_all");
    assert_eq!(switch_resp["result"]["policyName"], "allow-all");
    assert!(during_switch.iter().any(|m| is_event(m, "policy_changed")));
    assert!(during_switch.iter().any(|m| is_event(m, "permission_answered")));

    // Wait for prompt 12 to finish (may already be in during_switch).
    if !during_switch.iter().any(|m| m.get("id") == Some(&json!(12))) {
        let _ = ctrl.recv_until_id(12);
    }

    // Switch live to named policy `denyexec` and trigger another prompt.
    ctrl.send(&json!({"jsonrpc": "2.0", "id": 14, "method": "_backmux/set_policy", "params": {"mode": "named", "name": "denyexec"}}));
    let (_, r14) = ctrl.recv_until_id(14);
    assert_eq!(r14["result"]["mode"], "named");
    assert_eq!(r14["result"]["policyName"], "denyexec");

    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": 15, "method": "session/prompt",
        "params": {"sessionId": "s-pl", "prompt": [{"type": "text", "text": "run2"}]}
    }));
    let _ = ctrl.recv_until_id(15);

    let got = answers.lock().unwrap().clone();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0], (201, json!({"outcome": "selected", "optionId": "allow-1"})));
    assert_eq!(got[1], (201, json!({"outcome": "selected", "optionId": "reject-1"})));

    let seg1 = PathBuf::from(format!("{}.1", broker.event_log_path.display()));
    let records = EventLog::read_from(&seg1, 0).unwrap();
    let changes: Vec<&Value> = records
        .iter()
        .map(|r| &r.msg)
        .filter(|m| m["type"] == "policy_changed")
        .collect();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["mode"], "allow_all");
    assert_eq!(changes[1]["mode"], "named");
    assert_eq!(changes[1]["policyName"], "denyexec");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}
