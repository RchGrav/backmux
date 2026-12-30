//! Unit & integration tests for `#186` (supervisor identity normalization,
//! legacy verified process-name matching, MCP session allowlist & cross-project
//! targeting) and competing language track comparison (`rust` vs `blood`).
use super::*;
use crate::api::{
    self, CallerScope, Config, ExecutionId, ExecutionRef, Host, ProcessObservation, ProcessRef,
    ProcessState, StoreRef,
};
use crate::mcp::{McpServer, McpServerConfig};
use crate::personas::store::PersonaStore;
use std::fs;
use std::io::Cursor;
use std::os::unix::fs::DirBuilderExt;

pub(super) fn mk_store_and_projects() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let proj_a = dir.path().join("alpha");
    let proj_b = dir.path().join("beta");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    for p in [&proj_a, &proj_b] {
        fs::create_dir_all(p.join(".git")).unwrap();
    }
    (dir, store, proj_a, proj_b)
}

pub(super) fn process_obs(_store: &Path, proc_hex: &str, name: &str) -> ProcessObservation {
    let sref = StoreRef::try_from("a".repeat(16)).unwrap();
    let pref = ProcessRef::try_from(proc_hex.to_string()).unwrap();
    let eid = ExecutionId::try_from("0123456789abcdef0123456789abcdef".to_string()).unwrap();
    ProcessObservation {
        id: pref.clone(),
        store: sref.clone(),
        name: Some(name.to_string()),
        state: ProcessState::Running,
        kind: "pty".into(),
        execution: Some(ExecutionRef {
            store: sref,
            process: pref,
            id: eid,
        }),
        start_ns: Some("1000".into()),
        pid: Some(std::process::id() as i32),
        broker_pid: None,
        exit_code: None,
        term_signal: None,
        records_exit: true,
        auto_remove: false,
        console: true,
    }
}

pub(super) fn open_host_with_proc(
    store: &Path,
    cwd: &Path,
    operator: bool,
    proc_obs: Option<ProcessObservation>,
) -> Host {
    Host::open(Config {
        session_id: "test-sess".into(),
        store_dir: store.to_path_buf(),
        control: true,
        caller: CallerScope {
            operator,
            local_account: operator,
            cwd: Some(cwd.to_path_buf()),
            test_process: proc_obs,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap()
}

#[test]
fn issue_186_supervisor_normalization_legacy_name_match_and_spoof_rejection() {
    let (_tmp, store, proj_a, proj_b) = mk_store_and_projects();
    fs::write(
        store.join("d33946cab78e.json"),
        serde_json::to_vec(&json!({
            "id": "d33946cab78e",
            "name": "square_earth",
            "state": "running"
        }))
        .unwrap(),
    )
    .unwrap();

    let mut human = open_host_with_proc(&store, &proj_a, true, None);
    assert_eq!(
        human
            .call(
                "project.add",
                json!({ "path": proj_b.to_string_lossy() }),
                None
            )
            .unwrap()
            .body["status"],
        "ok"
    );

    let created = human
        .call(
            "todo.create",
            json!({ "title": "Normalized supervisor ticket", "supervisor": "square_earth" }),
            None,
        )
        .unwrap();
    let tid1 = created.body["data"]["issue"]["id"].as_i64().unwrap();
    let show1 = human
        .call("todo.show", json!({ "id": tid1 }), None)
        .unwrap();
    assert_eq!(show1.body["data"]["supervisor_id"], "d33946cab78e");

    let created_b = human
        .call(
            "todo.create",
            json!({
                "project": "beta",
                "title": "Legacy name-bound ticket",
                "state": "Supervisor Review",
                "supervisor": "square_earth"
            }),
            None,
        )
        .unwrap();
    let tid_b = created_b.body["data"]["issue"]["id"].as_i64().unwrap();
    {
        let p_b = api::native::Runner::new(human.config(), None)
            .task_path_for(Some("beta"))
            .unwrap();
        let jb = open(&p_b, false).unwrap();
        jb.db
            .execute(
                "UPDATE todo_tickets SET supervisor_id='square_earth' WHERE issue=?1",
                [tid_b],
            )
            .unwrap();
    }

    {
        let ps = PersonaStore::open(&store, true).unwrap();
        ps.create_persona("ag_aa11bb22cc33", "amber_sentinel", "seed")
            .unwrap();
    }
    assert_eq!(
        human
            .call(
                "todo.update",
                json!({ "project": "beta", "id": tid_b, "action": "assign", "note": "amber_sentinel" }),
                None,
            )
            .unwrap()
            .body["status"],
        "ok"
    );

    let mut unrelated_worker = open_host_with_proc(
        &store,
        &proj_a,
        false,
        Some(process_obs(&store, "111122223333", "other_worker")),
    );
    let denied_done = unrelated_worker
        .call(
            "todo.update",
            json!({ "project": "beta", "id": tid_b, "action": "state", "state": "Done" }),
            None,
        )
        .unwrap();
    assert_eq!(
        denied_done.body["error"]["code"],
        "supervised_ticket_requires_supervisor_review"
    );
    let denied_award = unrelated_worker
        .call(
            "persona.award",
            json!({
                "project": "beta",
                "to": "amber_sentinel",
                "coins": 20,
                "issue_id": tid_b,
                "accomplishment": "Attempted unauthorized mint"
            }),
            None,
        )
        .unwrap();
    assert_eq!(denied_award.body["error"]["code"], "deprecated_action");

    let mut sup_host = open_host_with_proc(
        &store,
        &proj_a,
        false,
        Some(process_obs(&store, "d33946cab78e", "square_earth")),
    );
    let reviewed = human.call("todo.review",json!({"project":"beta","id":tid_b,
        "review_score":4,"submission_rev":"cross-project-final","note":"Verified cross-project scheduler"}),None).unwrap();
    assert_eq!(reviewed.body["status"], "ok", "{}", reviewed.body);
    let ok_done = sup_host
        .call(
            "todo.update",
            json!({ "project": "beta", "id": tid_b, "action": "state", "state": "Done" }),
            None,
        )
        .unwrap();
    assert_eq!(ok_done.body["status"], "ok", "{}", ok_done.body);

    let ok_award = sup_host
        .call(
            "persona.award",
            json!({
                "project": "beta",
                "to": "amber_sentinel",
                "coins": 25,
                "issue_id": tid_b,
                "accomplishment": "Landed cross-project FluiTTY scheduler"
            }),
            None,
        )
        .unwrap();
    assert_eq!(ok_award.body["error"]["code"], "deprecated_action");
}

#[test]
fn issue_186_mcp_session_exposes_persona_actions_and_cross_project_todo() {
    let (_tmp, store, proj_a, proj_b) = mk_store_and_projects();
    let mut human = open_host_with_proc(&store, &proj_a, true, None);
    human
        .call(
            "project.add",
            json!({ "path": proj_b.to_string_lossy() }),
            None,
        )
        .unwrap();
    let t_b = human
        .call(
            "todo.create",
            json!({ "project": "beta", "title": "MCP cross-project ticket", "supervisor": "d33946cab78e" }),
            None,
        )
        .unwrap()
        .body["data"]["issue"]["id"]
        .as_i64()
        .unwrap();
    {
        let ps = PersonaStore::open(&store, true).unwrap();
        ps.create_persona("ag_123456123456", "cobalt_compass", "seed")
            .unwrap();
    }

    let mut mcp = McpServer::open(McpServerConfig {
        session_id: "d33946cab78e".into(),
        registry_path: store.join("mcp.json"),
        store_dir: store.clone(),
        verbs: Vec::new(),
        control: false,
        caller: CallerScope {
            cwd: Some(proj_a.clone()),
            test_process: Some(process_obs(&store, "d33946cab78e", "square_earth")),
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();

    assert!(mcp.config_allows_for_test("todo"));
    assert!(mcp.config_allows_for_test("agents"));

    let reqs = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"backmux_call","arguments":{"action":"todo.list","arguments":{"project":"beta"}}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"backmux_call","arguments":{"action":"persona.award","arguments":{"project":"beta","to":"cobalt_compass","coins":30,"issue_id":t_b,"accomplishment":"MCP M1 service"}}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"backmux_call","arguments":{"action":"persona.leaderboard","arguments":{"all":true}}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"backmux_call","arguments":{"action":"persona.dossier","arguments":{"target":"cobalt_compass","project":"beta"}}}}),
    ]
    .iter()
    .map(|v| format!("{v}\n"))
    .collect::<String>();

    let mut out = Vec::new();
    mcp.run_streams(Cursor::new(reqs.as_bytes()), &mut out)
        .unwrap();
    let resps: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resps.len(), 5);
    for (idx, resp) in resps.iter().enumerate().skip(1) {
        if idx == 2 {
            let body: Value =
                serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap())
                    .unwrap();
            assert_eq!(body["error"]["code"], "deprecated_action");
            continue;
        }
        assert_ne!(
            resp["result"]["isError"].as_bool(),
            Some(true),
            "MCP call {} failed: {resp}",
            idx + 1
        );
    }
    let list_body: Value =
        serde_json::from_str(resps[1]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(
        list_body["data"]["issues"][0]["title"],
        "MCP cross-project ticket"
    );
    let lb_body: Value =
        serde_json::from_str(resps[3]["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(lb_body["data"]["leaderboard"][0]["total_coins"], 0);
    assert_eq!(lb_body["data"]["leaderboard"][0]["evaluated_tickets"], 0);
}

#[test]
fn p1_p3_competing_tracks_rust_vs_blood_side_by_side_comparison() {
    let (_tmp, store, proj_a, _proj_b) = mk_store_and_projects();
    {
        let ps = PersonaStore::open(&store, true).unwrap();
        ps.create_persona("ag_188189190000", "quantum_bastion", "seed")
            .unwrap();
        ps.create_persona("ag_b100db100d00", "crimson_ledger", "seed")
            .unwrap();
    }
    let mut host = open_host_with_proc(&store, &proj_a, true, None);
    let rust_tkt = host
        .call(
            "todo.create",
            json!({ "title": "TIMING.md behavioral transport (Rust)" }),
            None,
        )
        .unwrap()
        .body["data"]["issue"]["id"]
        .as_i64()
        .unwrap();
    let blood_tkt = host
        .call(
            "todo.create",
            json!({ "title": "TIMING.md behavioral transport (Blood)" }),
            None,
        )
        .unwrap()
        .body["data"]["issue"]["id"]
        .as_i64()
        .unwrap();
    let bt4_tkt = host
        .call(
            "todo.create",
            json!({ "title": "BT4 maintainability modification (Blood)" }),
            None,
        )
        .unwrap()
        .body["data"]["issue"]["id"]
        .as_i64()
        .unwrap();

    // Each provider counter belongs to one assignment, so review/retry attempts
    // cannot inherit an issue-wide token total.
    let project = Project::resolve(&proj_a).unwrap();
    let journal = open(
        &store
            .join("tasks")
            .join(format!("{}.sqlite", project.scope)),
        false,
    )
    .unwrap();
    for (run, iid) in [(1, rust_tkt), (2, blood_tkt), (3, bt4_tkt)] {
        journal.db.execute(
            "INSERT INTO todo_runs(run,issue,revision,owner,role,agent,attempt,status,started_ms) VALUES (?1,?2,0,'test','implementation','native',0,'handoff',1000)",
            params![run, iid],
        ).unwrap();
    }
    drop(journal);

    host.call(
        "todo.observe_usage",
        json!({ "counter_key": "rust-bt", "issue_id": rust_tkt, "run": 1, "persona": "quantum_bastion", "provider": "google", "model": "gemini-2.5-pro", "total_tokens": 42_000, "has_start_baseline": true }),
        None,
    ).unwrap();
    host.call(
        "todo.observe_usage",
        json!({ "counter_key": "blood-bt", "issue_id": blood_tkt, "run": 2, "persona": "crimson_ledger", "provider": "openai", "model": "gpt-5-codex", "total_tokens": 58_000, "has_start_baseline": true }),
        None,
    ).unwrap();
    host.call(
        "todo.observe_usage",
        json!({ "counter_key": "blood-bt4", "issue_id": bt4_tkt, "run": 3, "persona": "crimson_ledger", "provider": "openai", "model": "gpt-5-codex", "total_tokens": 19_000, "has_start_baseline": true }),
        None,
    ).unwrap();

    host.call(
        "todo.attribute",
        json!({
            "issue_id": rust_tkt, "run": 1, "persona": "quantum_bastion", "role": "implementer",
            "provider": "google", "resolved_model": "gemini-2.5-pro", "reasoning_effort": "high",
            "task_family": "behavioral-transport", "track": "rust", "language": "rust",
            "attempt_kind": "implementation", "started_ms": 1_000, "finished_ms": 181_000,
            "outcome": "approved_first_pass",
            "metrics": { "p50_us": 9.4, "p99_us": 24.1, "throughput_mb_s": 910.0, "differential_pass": true }
        }),
        None,
    ).unwrap();
    host.call(
        "todo.attribute",
        json!({
            "issue_id": blood_tkt, "run": 2, "persona": "crimson_ledger", "role": "implementer",
            "provider": "openai", "resolved_model": "gpt-5-codex", "reasoning_effort": "high",
            "task_family": "behavioral-transport", "track": "blood", "language": "blood",
            "attempt_kind": "implementation", "started_ms": 2_000, "finished_ms": 242_000,
            "review_findings": 1, "rework_count": 1, "outcome": "approved_after_rework",
            "metrics": { "p50_us": 11.2, "p99_us": 29.8, "throughput_mb_s": 845.0, "differential_pass": true }
        }),
        None,
    ).unwrap();
    host.call(
        "todo.attribute",
        json!({
            "issue_id": bt4_tkt, "run": 3, "persona": "crimson_ledger", "role": "implementer",
            "provider": "openai", "resolved_model": "gpt-5-codex", "reasoning_effort": "high",
            "task_family": "behavioral-transport", "track": "blood", "language": "blood",
            "attempt_kind": "maintainability_modification", "started_ms": 250_000, "finished_ms": 310_000,
            "outcome": "approved_first_pass",
            "metrics": { "loc_modified": 38, "differential_pass": true }
        }),
        None,
    ).unwrap();

    let cmp = host
        .call(
            "todo.performance",
            json!({ "by": "track", "task_family": "behavioral-transport" }),
            None,
        )
        .unwrap();
    assert_eq!(cmp.body["status"], "ok", "{}", cmp.body);
    let tracks = cmp.body["data"]["task_families"][0]["tracks"]
        .as_array()
        .unwrap();
    assert_eq!(tracks.len(), 2);
    let blood = tracks.iter().find(|t| t["track"] == "blood").unwrap();
    let rust = tracks.iter().find(|t| t["track"] == "rust").unwrap();

    assert_eq!(rust["personas"], json!(["quantum_bastion"]));
    assert_eq!(rust["billed_tokens_observed_total"], 42_000);
    assert_eq!(rust["total_wall_duration_ms"], 180_000);
    assert_eq!(rust["first_pass_rate"], 1.0);
    assert_eq!(
        rust["benchmark_and_maintainability_metrics"][0]["metrics"]["p50_us"],
        9.4
    );

    assert_eq!(blood["personas"], json!(["crimson_ledger"]));
    assert_eq!(blood["maintainability_modification_attempts"], 1);
    assert_eq!(blood["billed_tokens_observed_total"], 77_000);
    assert_eq!(blood["total_wall_duration_ms"], 300_000);
    assert_eq!(blood["verified_defects"], 1);
    assert_eq!(blood["rework_count"], 1);
    assert_eq!(
        blood["benchmark_and_maintainability_metrics"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
