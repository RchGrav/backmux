//! Persistent worker attempts and the explicitly qualified #214/c1355 baseline.
use super::*;

fn journal(count: usize) -> Journal {
    let j = open(Path::new("/missing-binding-tests/journal"), false).unwrap();
    for n in 1..=count {
        j.write_ticket(
            true,
            &json!({"title":format!("Task {n}")}),
            &json!({"id":"operator"}),
            true,
        )
        .unwrap();
    }
    j
}
fn bind(j: &Journal, args: Value) -> Value {
    j.transaction(|| binding::bind(j, None, &args)).unwrap()
}

#[test]
fn persistent_agent_sequential_attempts_keep_recordings_usage_reviews_and_coins_separate() {
    let j = journal(2);
    let dir = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .arg(dir.path())
        .status()
        .unwrap()
        .success());
    let first = json!({"id":1,"proc_id":"012345abcdef","persona_id":"persona_worker","persona_name":"persistent_worker",
        "persistent":true,"workspace":dir.path(),"provider":"openai","model":"gpt-6-astra","reasoning_effort":"high",
        "start_ns":1000000001_i64,"end_ns":2000000002_i64,"input_tokens":100,"cache_read_tokens":200,"output_tokens":30,
        "review_outcome":"rework","findings_count":2,"loc_added":20,"loc_removed":3});
    let a = bind(&j, first.clone());
    let mut repeat = first;
    repeat["run"] = a["run"].clone();
    bind(&j, repeat);
    let b = bind(
        &j,
        json!({"id":2,"proc_id":"012345abcdef","persona_id":"persona_worker","persona_name":"persistent_worker",
        "persistent":true,"workspace":dir.path(),"provider":"google","model":"gemini-4-neon-high","reasoning_effort":"high",
        "start_ns":2000000002_i64,"end_ns":3000000003_i64,"input_tokens":50,"cache_read_tokens":400,"output_tokens":60,
        "review_outcome":"pass","findings_count":0}),
    );
    assert_ne!(a["run"], b["run"]);
    assert_eq!(
        a["session"],
        "recording:012345abcdef@1000000001..2000000002"
    );
    assert_eq!(
        b["session"],
        "recording:012345abcdef@2000000002..3000000003"
    );
    let ar = a["run"].as_i64().unwrap();
    let br = b["run"].as_i64().unwrap();
    assert!(binding::persistent(&j, ar).unwrap());
    assert_eq!(j.usage(ar).unwrap()["total_tokens"], 330);
    assert_eq!(j.usage(ar).unwrap()["cache_read_tokens"], 200);
    assert_eq!(j.usage(br).unwrap()["total_tokens"], 510);
    assert_eq!(
        j.db.query_row("SELECT count(*) FROM todo_telemetry", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    attribution::link_coin_award_idempotent(
        &j,
        "award-a",
        1,
        "persona_worker",
        Some("persistent_worker"),
        5,
        "implementation",
        "rework fixed",
        Some("supervisor"),
        None,
    )
    .unwrap();
    attribution::link_coin_award_idempotent(
        &j,
        "award-b",
        2,
        "persona_worker",
        Some("persistent_worker"),
        10,
        "implementation",
        "accepted",
        Some("supervisor"),
        None,
    )
    .unwrap();
    let coins: i64 =
        j.db.query_row(
            "SELECT coins FROM todo_attempt_coins WHERE attempt_id=?",
            [a["attempt_id"].as_i64()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(coins, 5);
    binding::finish(&j, ar, 9000000000).unwrap();
    let session: String =
        j.db.query_row("SELECT session FROM todo_runs WHERE run=?", [ar], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(session, a["session"].as_str().unwrap());
}

#[test]
fn active_claims_and_interval_identity_are_atomic_and_immutable() {
    let j = journal(2);
    let first = bind(
        &j,
        json!({"id":1,"proc_id":"abc","start_ns":100,"persistent":true}),
    );
    assert!(j
        .transaction(|| binding::bind(&j, None, &json!({"id":2,"proc_id":"abc","start_ns":200})))
        .is_err());
    assert_eq!(
        j.db.query_row("SELECT count(*) FROM todo_runs", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(j
        .transaction(|| binding::bind(&j, None, &json!({"run":first["run"],"proc_id":"other"})))
        .is_err());
    let done = bind(
        &j,
        json!({"run":first["run"],"end_ns":200,"status":"handoff"}),
    );
    let update = bind(
        &j,
        json!({"run":first["run"],"input_tokens":2,"cache_read_tokens":3,"output_tokens":4}),
    );
    assert_eq!(done["session"], update["session"]);
    let status: String =
        j.db.query_row(
            "SELECT status FROM todo_runs WHERE run=?",
            [first["run"].as_i64()],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status, "handoff");
    bind(&j, json!({"id":2,"proc_id":"abc","start_ns":200}));
}

#[test]
fn recovered_baseline_preserves_exact_counts_and_explicit_measurement_gaps() {
    // #214 comment 1355, recovered 2026-12-30. T1 was bundled with #193/#195;
    // BT1 preceded native capture; T3 and BT2/BT3 windows were still open.
    let j = journal(213);
    let day = 1_798_588_800_000_000_000_i64; // 2026-12-30T00:00:00Z
    let ns = |h: i64, m: i64, s: i64| day + (h * 3600 + m * 60 + s) * 1_000_000_000;
    let t1 = bind(
        &j,
        json!({"id":188,"external_key":"c1355:rust-t1","proc_id":"ab094c9d0e44",
        "persona":"quantum_bastion","provider":"google","model":"gemini-4-neon-high","reasoning_effort":"high","track":"rust",
        "start_ns":ns(0,34,39),"end_ns":ns(1,1,24),"review_outcome":"rework","findings_count":2,
        "metrics":{"measurement_scope":"bundled with #193 and #195; not isolated ticket usage",
            "bundle_input_tokens":921268,"bundle_cache_read_tokens":31160480,"bundle_output_tokens":174768}}),
    );
    assert!(j.usage(t1["run"].as_i64().unwrap()).unwrap().is_null());
    let t2_args = json!({"id":189,"external_key":"c1355:rust-t2","proc_id":"ab094c9d0e44",
        "persona":"quantum_bastion","provider":"google","model":"gemini-4-neon-high","reasoning_effort":"high","track":"rust",
        "start_ns":ns(1,2,55),"end_ns":ns(1,17,47),"input_tokens":221654,"cache_read_tokens":21195949,"output_tokens":94016,
        "review_outcome":"rework","findings_count":4});
    let t2 = bind(&j, t2_args.clone());
    assert_eq!(bind(&j, t2_args)["run"], t2["run"]);
    assert_eq!(
        j.usage(t2["run"].as_i64().unwrap()).unwrap()["total_tokens"],
        21511619
    );
    let t3 = bind(
        &j,
        json!({"id":190,"external_key":"c1355:rust-t3","proc_id":"ab094c9d0e44",
        "start_ns":ns(1,21,3),"provider":"google","model":"gemini-4-neon-high","reasoning_effort":"high",
        "input_tokens":61877,"cache_read_tokens":7497332,"output_tokens":40696,
        "metrics":{"measurement_scope":"16 pure T3 turns only; later T2 rework excluded","completion_unknown":true}}),
    );
    assert!(t3["end_ns"].is_null());
    let bt1 = bind(
        &j,
        json!({"id":211,"external_key":"c1355:blood-bt1","recording_missing":"Internal subagent; native .pinot began at BT2",
        "persona":"crimson_ledger","provider":"google","model":"gemini-4-carbon-high","reasoning_effort":"high","track":"blood",
        "started_ms":ns(1,5,4)/1000000,"finished_ms":ns(1,27,40)/1000000,"wall_ms":1200000,
        "input_tokens":449577,"cache_read_tokens":7689155,"output_tokens":100338,
        "review_outcome":"rework","findings_count":3,"metrics":{"committed_loc":3114,"commit":"f3eb8713",
        "active_intervals_utc":["01:05:04..01:08:00","01:10:36..01:27:40"]}}),
    );
    assert!(bt1["session"].is_null());
    assert_eq!(
        j.usage(bt1["run"].as_i64().unwrap()).unwrap()["total_tokens"],
        8239070
    );
    let bt2 = bind(
        &j,
        json!({"id":212,"external_key":"c1355:blood-bundle","proc_id":"a342569833d3",
        "start_ns":ns(1,29,51),"provider":"google","model":"gemini-4-neon-high","reasoning_effort":"high",
        "metrics":{"measurement_scope":"joint BT2 + BT3 + BT1 rework","related_ticket_ids":[211,212,213],"tokens_missing":true}}),
    );
    assert!(j.usage(bt2["run"].as_i64().unwrap()).unwrap().is_null());
    // No invented per-ticket split or duplicate recording claim for #213.
    assert_eq!(
        j.db.query_row("SELECT count(*) FROM todo_runs WHERE issue=213", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
}

#[test]
fn collected_loc_covers_commits_and_explicit_zero_is_preserved() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let ws = dir.path().join("custom-worktree");
    std::fs::create_dir(&ws).unwrap();
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .current_dir(&ws)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid"
            ])
            .args(args)
            .output()
            .unwrap()
            .status
            .success());
    };
    git(&["init", "-q"]);
    std::fs::write(ws.join("file"), "initial\n").unwrap();
    git(&["add", "file"]);
    git(&["commit", "-qm", "initial"]);
    let path = dir.path().join("journal.sqlite");
    {
        let j = open(&path, true).unwrap();
        j.write_ticket(
            true,
            &json!({"title":"Committed LOC"}),
            &json!({"id":"tester"}),
            true,
        )
        .unwrap();
    }
    let mut args = json!({"id":1,"proc_id":"abcdef","workspace":ws,"start_ns":1000000000});
    binding::prepare_measurements(&path, &mut args).unwrap();
    let run = {
        let j = open(&path, false).unwrap();
        bind(&j, args)["run"].as_i64().unwrap()
    };
    std::fs::write(ws.join("file"), "initial\nadded\n").unwrap();
    git(&["add", "file"]);
    git(&["commit", "-qm", "attempt"]);
    let mut finish = json!({"run":run,"end_ns":2000000000,"loc_removed":0});
    binding::prepare_measurements(&path, &mut finish).unwrap();
    assert_eq!(finish["loc_added"], 1);
    assert_eq!(finish["loc_removed"], 0);
    let j = open(&path, false).unwrap();
    bind(&j, finish);
    assert_eq!(
        binding::details(&j, run).unwrap()["metrics"]["loc_added"],
        1
    );
    drop(j);
    std::fs::write(ws.join("file"), "initial\nadded\nlater attempt\n").unwrap();
    let mut late = json!({"run":run,"input_tokens":5});
    binding::prepare_measurements(&path, &mut late).unwrap();
    assert!(late.get("loc_added").is_none());
    {
        let j = open(&path, false).unwrap();
        bind(&j, late);
        assert_eq!(
            binding::details(&j, run).unwrap()["metrics"]["loc_added"],
            1
        );
    }
    let mut explicit = json!({"run":run,"loc_added":0,"loc_removed":0});
    binding::prepare_measurements(&path, &mut explicit).unwrap();
    assert_eq!(explicit["loc_added"], 0);
}

#[test]
fn partial_totals_and_late_review_preserve_existing_evidence() {
    let j = journal(1);
    let bound = bind(
        &j,
        json!({"id":1,"proc_id":"abcdef","start_ns":1000000000,"end_ns":5000000000_i64,
        "input_tokens":10,"cache_read_tokens":100,"output_tokens":5,"wall_ms":2000,
        "loc_added":8,"loc_removed":2,"review_outcome":"rework","findings_count":3}),
    );
    let run = bound["run"].as_i64().unwrap();
    bind(
        &j,
        json!({"run":run,"input_tokens":20,"review_outcome":"rework"}),
    );
    let usage = j.usage(run).unwrap();
    assert_eq!(usage["input_tokens"], 20);
    assert_eq!(usage["cache_read_tokens"], 100);
    assert_eq!(usage["total_tokens"], 125);
    assert_eq!(
        binding::details(&j, run).unwrap()["metrics"]["wall_ms"],
        2000
    );
    let evidence: (i64, i64, i64) =
        j.db.query_row(
            "SELECT findings_count,loc_added,loc_removed FROM todo_telemetry WHERE run=?",
            [run],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(evidence, (3, 8, 2));
    bind(&j, json!({"run":run,"review_outcome":"pass"}));
    assert_eq!(
        j.db.query_row(
            "SELECT rework_count FROM todo_attempts WHERE run=?",
            [run],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert!(j
        .transaction(|| binding::bind(&j, None, &json!({"run":run,"input_tokens":1})))
        .is_err());
    assert!(j
        .transaction(|| binding::bind(&j, None, &json!({"run":run,"status":"running"})))
        .is_err());
    assert_eq!(j.usage(run).unwrap(), usage);
}

#[test]
fn reviewer_usage_update_does_not_replace_bound_worker_persona() {
    use super::tests_issue_186_and_tracks::{
        mk_store_and_projects, open_host_with_proc, process_obs,
    };
    use crate::personas::store::PersonaStore;
    let (_tmp, store, project, _) = mk_store_and_projects();
    {
        let personas = PersonaStore::open(&store, true).unwrap();
        personas
            .create_persona("ag_aaaa11112222", "worker", "seed")
            .unwrap();
        personas
            .create_persona("ag_bbbb33334444", "reviewer", "seed")
            .unwrap();
        personas
            .bind_active_lease("abcdef123456", "ag_bbbb33334444", "test", None)
            .unwrap();
    }
    let mut human = open_host_with_proc(&store, &project, true, None);
    let created = human
        .call("todo.create", json!({"title":"Identity retention"}), None)
        .unwrap();
    let id = created.body["data"]["issue"]["id"].clone();
    let bound = human
        .call(
            "todo.bind_run",
            json!({"id":id,"proc_id":"123456abcdef","start_ns":1000000000,
        "end_ns":2000000000,"persona_id":"ag_aaaa11112222"}),
            None,
        )
        .unwrap();
    assert_eq!(bound.body["status"], "ok", "{}", bound.body);
    let run = bound.body["data"]["run"].clone();
    let mut reviewer = open_host_with_proc(
        &store,
        &project,
        false,
        Some(process_obs(&store, "abcdef123456", "reviewer")),
    );
    let updated = reviewer
        .call("todo.bind_run", json!({"run":run,"input_tokens":10}), None)
        .unwrap();
    assert_eq!(updated.body["status"], "ok", "{}", updated.body);
    let runs = human.call("todo.runs", json!({"id":id}), None).unwrap();
    assert_eq!(
        runs.body["data"]["runs"][0]["persona_id"],
        "ag_aaaa11112222"
    );
}

#[test]
fn late_runtime_evidence_preserves_supervisor_status() {
    let j = journal(1);
    let bound = bind(
        &j,
        json!({"id":1,"proc_id":"012345abcdef",
        "start_ns":1000000000_i64,"end_ns":2000000000_i64}),
    );
    let run = bound["run"].as_i64().unwrap();
    for status in ["continuation", "retry", "interrupted"] {
        j.db.execute(
            "UPDATE todo_runs SET status=?1 WHERE run=?2",
            params![status, run],
        )
        .unwrap();
        bind(
            &j,
            json!({"run":run,"provider":"google","model":"gemini-observed",
            "reasoning_effort":"medium"}),
        );
        let stored: String =
            j.db.query_row("SELECT status FROM todo_runs WHERE run=?", [run], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(stored, status);
    }
    assert!(j
        .transaction(|| binding::bind(&j, None, &json!({"run":run,"status":"unsupported"})))
        .is_err());
}
