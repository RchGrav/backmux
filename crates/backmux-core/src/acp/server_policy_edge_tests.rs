//! Edge-case broker policy tests: unsandboxed `allow` -> `ask` downgrade,
//! no-controller denial, `allow_all` revert on controller detach, implicit
//! sandbox fallback to `Ask`, and explicit `--sandbox` fail-closed refusal.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

use crate::acp::event_log::EventLog;
use crate::acp::policy::{default_policy, parse_policy_text, BrokerPolicy};
use crate::acp::server::{run_acp_server, AcpServerConfig};
use crate::acp::server_fix_tests::{is_event, join};
use crate::acp::server_policy_tests::{perm_request, start_with_policy};
use crate::acp::server_sandbox::SandboxSpawnError;
use crate::acp::server_tests::{temp_store, TestClient};

#[test]
fn unsandboxed_named_policy_downgrades_allow_to_ask_while_keeping_deny() {
    let store = temp_store("pol-unsb");
    let home = store.join("home");
    fs::create_dir_all(&home).unwrap();

    let spec = parse_policy_text(
        "mixed",
        "permission read allow\npermission execute deny\n",
    )
    .unwrap();

    let answers: Arc<Mutex<Vec<(i64, Value)>>> = Arc::new(Mutex::new(Vec::new()));
    let answers_c = Arc::clone(&answers);
    let pending: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let pending_c = Arc::clone(&pending);

    let (broker, agent, _) = start_with_policy(
        &store,
        &home,
        "pu1",
        "s-pu",
        BrokerPolicy::Named(spec),
        false, // unsandboxed!
        move |m, w| {
            if m["method"] == "session/prompt" {
                *pending_c.lock().unwrap() = Some(m["id"].clone());
                let opts = json!([
                    {"optionId": "ok", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                ]);
                writeln!(w, "{}", perm_request(301, "s-pu", Some("execute"), opts.clone())).unwrap();
                writeln!(w, "{}", perm_request(302, "s-pu", Some("read"), opts)).unwrap();
            } else if m.get("method").is_none() && m.get("id").is_some() {
                let id = m["id"].as_i64().unwrap();
                answers_c.lock().unwrap().push((id, m["result"]["outcome"].clone()));
                if id == 302 {
                    if let Some(pid) = pending_c.lock().unwrap().take() {
                        writeln!(w, "{}", json!({"jsonrpc": "2.0", "id": pid, "result": {"stopReason": "end_turn"}})).unwrap();
                    }
                }
            }
        },
    );

    let mut ctrl = TestClient::connect(&broker.socket_path);
    let (_, jresp) = join(&mut ctrl, 1, "s-pu");
    assert_eq!(jresp["result"]["_meta"]["backmux"]["sandboxed"], false);

    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": 2, "method": "session/prompt",
        "params": {"sessionId": "s-pu", "prompt": [{"type": "text", "text": "go"}]}
    }));
    // `execute` is still auto-denied; `read` MUST ask controller because agent is unsandboxed!
    let req = loop {
        let m = ctrl.recv();
        if m["method"] == "session/request_permission" {
            break m;
        }
    };
    assert_eq!(req["params"]["toolCall"]["kind"], "read");
    ctrl.send(&json!({
        "jsonrpc": "2.0", "id": req["id"],
        "result": {"outcome": {"outcome": "selected", "optionId": "ok"}}
    }));
    let _ = ctrl.recv_until_id(2);

    let got = answers.lock().unwrap().clone();
    assert_eq!(got.len(), 2);
    assert_eq!(got[0], (301, json!({"outcome": "selected", "optionId": "no"})));
    assert_eq!(got[1], (302, json!({"outcome": "selected", "optionId": "ok"})));

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn ask_without_controller_denies_immediately_and_logs_no_controller() {
    let store = temp_store("pol-noctrl");
    let home = store.join("home");
    fs::create_dir_all(&home).unwrap();

    let got_answer: Arc<Mutex<Option<Value>>> = Arc::new(Mutex::new(None));
    let got_c = Arc::clone(&got_answer);

    let (broker, agent, _) = start_with_policy(
        &store,
        &home,
        "pn1",
        "s-pn",
        BrokerPolicy::Ask,
        false,
        move |m, w| {
            if m["method"] == "session/prompt" {
                writeln!(
                    w,
                    "{}",
                    perm_request(
                        401,
                        "s-pn",
                        Some("execute"),
                        json!([
                            {"optionId": "ok", "name": "Allow", "kind": "allow_once"},
                            {"optionId": "no", "name": "Reject", "kind": "reject_once"},
                        ])
                    )
                )
                .unwrap();
            } else if m.get("method").is_none() && m["id"] == 401 {
                *got_c.lock().unwrap() = Some(m["result"]["outcome"].clone());
            }
        },
    );

    // Connect a controller, trigger prompt, then disconnect BEFORE the agent answers? Even simpler:
    // connect an OBSERVER (so no controller exists) and send an unsolicited agent permission via
    // a second test — here let's connect controller, send prompt, wait? Actually if we trigger
    // via a controller that disconnects? Better: emit permission directly on startup with no controller!
    drop(broker.shutdown_and_join());
    let _ = agent.join();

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
        // No controller is connected: agent requests permission -> must be denied immediately!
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
        false,
    )
    .unwrap();

    let got = ans_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    assert_eq!(
        got,
        json!({"outcome": "selected", "optionId": "no"}),
        "ask with no controller must deny immediately"
    );

    let seg1 = PathBuf::from(format!("{}.1", broker2.event_log_path.display()));
    let records = EventLog::read_from(&seg1, 0).unwrap();
    assert!(records
        .iter()
        .any(|r| r.msg["type"] == "permission_answered" && r.msg["decidedBy"] == "no_controller"));

    broker2.shutdown_and_join().unwrap();
    let _ = a2.join();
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
        false,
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

    // Controller disconnects -> broker reverts allow_all back to launch policy (`ask`)!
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

    // A new controller joining sees `ask`, NOT `allow_all`!
    let mut c2 = TestClient::connect(&broker.socket_path);
    let (_, j2) = join(&mut c2, 1, "s-pr");
    assert_eq!(j2["result"]["_meta"]["backmux"]["policyMode"], "ask");

    broker.shutdown_and_join().unwrap();
    let _ = agent.join();
    let _ = fs::remove_dir_all(&store);
}

#[test]
fn sandbox_unavailable_falls_back_to_ask_and_logs_sandbox_fallback() {
    let store = temp_store("pol-sbfb");
    fs::create_dir_all(&store).unwrap();
    let script = store.join("mini_agent.py");
    fs::write(
        &script,
        concat!(
            "import json, sys\n",
            "for line in sys.stdin:\n",
            "    m = json.loads(line)\n",
            "    if m.get('method') == 'initialize':\n",
            "        print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':{'protocolVersion':1,'agentCapabilities':{}}}), flush=True)\n",
            "    elif m.get('method') == 'session/new':\n",
            "        print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':{'sessionId':'fb-1'}}), flush=True)\n",
            "    elif m.get('method') == 'session/prompt':\n",
            "        print(json.dumps({'jsonrpc':'2.0','id':m['id'],'result':{'stopReason':'end_turn'}}), flush=True)\n",
            "        break\n",
        ),
    )
    .unwrap();

    // Explicit --sandbox refuses to fall back when sandbox is unavailable.
    let explicit_cfg = AcpServerConfig {
        id: "fb-explicit".into(),
        store_dir: store.clone(),
        backmux_bin: None,
        host: None,
        cwd: Some(store.to_string_lossy().into_owned()),
        harness: None,
        command: vec!["python3".into(), script.to_string_lossy().into_owned()],
        policy: BrokerPolicy::Named(default_policy()),
        sandbox: Some(true),
        sandbox_policy_name: Some("default".into()),
        sandbox_spawn: Some(Arc::new(|_, _, _, _, _, _| {
            Err(SandboxSpawnError::Unavailable("userns blocked".into()))
        })),
    };
    let explicit_err = run_acp_server(&explicit_cfg, None).unwrap_err();
    assert!(
        explicit_err.to_string().contains("userns blocked"),
        "explicit --sandbox must fail closed: {explicit_err}"
    );

    // Implicit policy sandbox (sandbox: None) falls back cleanly to Ask and logs sandbox_fallback.
    let (bound_tx, bound_rx) = mpsc::channel();
    let cfg = AcpServerConfig {
        id: "fb1".into(),
        store_dir: store.clone(),
        backmux_bin: None,
        host: None,
        cwd: Some(store.to_string_lossy().into_owned()),
        harness: None,
        command: vec!["python3".into(), script.to_string_lossy().into_owned()],
        policy: BrokerPolicy::Named(default_policy()),
        sandbox: None,
        sandbox_policy_name: Some("default".into()),
        sandbox_spawn: Some(Arc::new(move |_, _, _, _, _, _| {
            let _ = bound_tx.send(());
            Err(SandboxSpawnError::Unavailable("userns blocked".into()))
        })),
    };

    let sock = store.join("console").join("fb1.acp.sock");
    let srv = thread::spawn(move || run_acp_server(&cfg, None));
    bound_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut c = TestClient::connect(&sock);
    let (_, jresp) = join(&mut c, 1, "fb-1");
    let meta = &jresp["result"]["_meta"]["backmux"];
    assert_eq!(meta["sandboxed"], false);
    assert_eq!(meta["policyMode"], "ask", "fallback must be Ask, never default/allow-all");
    assert!(meta["sandboxFallback"]
        .as_str()
        .unwrap_or("")
        .contains("userns blocked"));

    let seg1 = store.join("logs").join("fb1.acp.1");
    let records = EventLog::read_from(&seg1, 0).unwrap();
    assert!(records.iter().any(|r| r.msg["type"] == "sandbox_fallback"));

    // Ask the mini_agent to exit cleanly so `srv` terminates cleanly.
    c.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "session/prompt", "params": {"sessionId": "fb-1", "prompt": []}}));
    let _ = c.recv_until_id(2);
    drop(c);
    let _ = srv.join();
    let _ = fs::remove_dir_all(&store);
}
