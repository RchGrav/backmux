//! Adversarial security, `Runner::participant()` end-to-end, lease lifecycle,
//! and SQLite concurrency tests for `#46.1`, `#46.2`, `#46.3`, and `#46.7`.
use super::perks::claim_or_reincarnate_on_launch_with_pid;
use super::store::{read_only_help_card, PersonaStore};
use super::PersonaStatus;
use crate::api::launch::{LaunchMode, LaunchPlan};
use crate::api::{Config, Host, ProcessObservation, ProcessRef, ProcessState, StoreRef};
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn make_proc_obs(run_id: &str, name: &str) -> ProcessObservation {
    ProcessObservation {
        id: serde_json::from_value::<ProcessRef>(json!(run_id)).unwrap(),
        store: serde_json::from_value::<StoreRef>(json!("0123456789abcdef")).unwrap(),
        name: Some(name.into()),
        state: ProcessState::Running,
        kind: "pty".into(),
        execution: None,
        start_ns: None,
        pid: Some(std::process::id() as i32),
        broker_pid: None,
        exit_code: None,
        term_signal: None,
        records_exit: true,
        auto_remove: false,
        console: true,
    }
}

fn make_agent_host(store: &Path, cwd: &Path, run_id: &str, name: &str) -> Host {
    let mut cfg = Config {
        store_dir: store.to_path_buf(),
        session_id: "test".into(),
        control: true,
        ..Config::default()
    };
    // Mimics `Application::local_client`: `local_account = true` even when invoked by an agent CLI!
    cfg.caller.local_account = true;
    cfg.caller.operator = false;
    cfg.caller.cwd = Some(cwd.to_path_buf());
    cfg.caller.test_process = Some(make_proc_obs(run_id, name));
    Host::open(cfg).unwrap()
}

fn make_human_host(store: &Path, cwd: &Path) -> Host {
    let mut cfg = Config {
        store_dir: store.to_path_buf(),
        session_id: "test".into(),
        control: true,
        ..Config::default()
    };
    cfg.caller.local_account = true;
    cfg.caller.operator = true;
    cfg.caller.cwd = Some(cwd.to_path_buf());
    Host::open(cfg).unwrap()
}

fn init_git_project(dir: &Path) {
    let st = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(st.success());
    std::fs::write(dir.join("README.md"), "proj\n").unwrap();
    for args in [
        &["add", "README.md"][..],
        &["commit", "-q", "-m", "init"][..],
    ] {
        let st = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap();
        assert!(st.success());
    }
}

#[test]
fn adversarial_coin_theft_persona_hijack_and_arbitrary_minting_blocked() {
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path().join("store");
    let proj_dir = tmp.path().join("proj");
    std::fs::create_dir_all(&store_dir).unwrap();
    std::fs::create_dir_all(&proj_dir).unwrap();
    init_git_project(&proj_dir);

    let store = PersonaStore::open(&store_dir, true).unwrap();
    store
        .create_persona("ag_111111111111", "victim_rich", "account:501")
        .unwrap();
    store
        .create_persona("ag_222222222222", "attacker_agent", "account:501")
        .unwrap();
    store
        .create_persona("ag_333333333333", "supervisor_agent", "account:501")
        .unwrap();
    store.db.execute("UPDATE personas SET total_coins=26,evaluated_tickets=1 WHERE persona_id='ag_111111111111'", []).unwrap();
    store
        .bind_active_lease("aaaa11111111", "ag_111111111111", "local", None)
        .unwrap();
    store
        .bind_active_lease("bbbb22222222", "ag_222222222222", "local", None)
        .unwrap();
    store
        .bind_active_lease("cccc33333333", "ag_333333333333", "local", None)
        .unwrap();
    drop(store);

    // Even if attacker sets BACKMUX_PERSONA_ID=ag_111111111111 in env, Host MUST ignore it!
    std::env::set_var("BACKMUX_PERSONA_ID", "ag_111111111111");
    let mut attacker = make_agent_host(&store_dir, &proj_dir, "bbbb22222222", "attacker_agent");

    // 1. Legacy transfer is retired and cannot change either persona.
    let r = attacker
        .call(
            "persona.transfer",
            json!({"to": "ag_222222222222", "amount": 50}),
            Some(false),
        )
        .unwrap();
    assert_ne!(r.body["status"], "ok");

    // 2. Supplying --from does not revive retired transfer.
    let r = attacker
        .call(
            "persona.transfer",
            json!({"from": "ag_111111111111", "to": "ag_222222222222", "amount": 50}),
            Some(false),
        )
        .unwrap();
    assert_eq!(r.body["error"]["code"], "deprecated_action");

    // 3. Consolidate victim into attacker must be forbidden.
    let r = attacker
        .call(
            "persona.consolidate",
            json!({"from": "ag_111111111111", "into": "ag_222222222222"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(r.body["error"]["code"], "forbidden");

    // 4. Free rename still cannot mutate another persona.
    let r = attacker
        .call(
            "persona.rename",
            json!({"target": "ag_111111111111", "name": "stolen_name"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(r.body["error"]["code"], "forbidden");

    // 5. Overwrite victim's self-notes must be forbidden.
    let r = attacker
        .call(
            "persona.note_self",
            json!({"target": "ag_111111111111", "body": "poisoned diary"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(r.body["error"]["code"], "forbidden");

    // 6. Calling persona.reincarnate as non-human must be forbidden.
    let r = attacker
        .call(
            "persona.reincarnate",
            json!({"run_id": "deadbeef1234", "persona_id": "ag_111111111111"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(r.body["error"]["code"], "forbidden");

    // 7. Arbitrary minting is retired, including calls from otherwise trusted clients.
    let r = attacker
        .call(
            "persona.award",
            json!({"to":"ag_222222222222","coins":500,"accomplishment":"free money"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(r.body["error"]["code"], "deprecated_action");
    let store = PersonaStore::open(&store_dir, false).unwrap();

    // Victim's balance and state remain 100% untouched!
    let victim = store.get_by_id("ag_111111111111").unwrap().unwrap();
    assert_eq!(victim.total_coins, 26);
    assert!(victim.consolidated_into.is_none());
    std::env::remove_var("BACKMUX_PERSONA_ID");
}

#[test]
fn participant_emits_real_persona_id_enabling_supervisor_auth_and_blocking_self_farming() {
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path().join("store");
    let proj_dir = tmp.path().join("proj");
    std::fs::create_dir_all(&store_dir).unwrap();
    std::fs::create_dir_all(&proj_dir).unwrap();
    init_git_project(&proj_dir);

    let store = PersonaStore::open(&store_dir, true).unwrap();
    store
        .create_persona("ag_111111111111", "sup_alpha", "account:501")
        .unwrap();
    store
        .create_persona("ag_222222222222", "worker_beta", "account:501")
        .unwrap();
    store
        .bind_active_lease("1111aaaa2222", "ag_111111111111", "local", None)
        .unwrap();
    store
        .bind_active_lease("3333bbbb4444", "ag_222222222222", "local", None)
        .unwrap();
    drop(store);

    let mut human = make_human_host(&store_dir, &proj_dir);
    let mut sup = make_agent_host(&store_dir, &proj_dir, "1111aaaa2222", "sup_alpha");
    let mut worker = make_agent_host(&store_dir, &proj_dir, "3333bbbb4444", "worker_beta");

    // Exploit attempt: worker creates unsupervised critical ticket, assigns self, marks Done --accomplishment.
    let self_t = worker
        .call(
            "todo.create",
            json!({"title": "Self-Farm Exploit", "priority": "critical"}),
            Some(false),
        )
        .unwrap();
    let self_id = self_t.body["data"]["issue"]["id"].as_i64().unwrap();
    worker
        .call(
            "todo.update",
            json!({"id": self_id, "action": "assign", "note": "ag_222222222222"}),
            Some(false),
        )
        .unwrap();
    let done_res = worker
        .call(
            "todo.update",
            json!({"id": self_id, "action": "state", "state": "Done", "accomplishment": "ok"}),
            Some(false),
        )
        .unwrap();
    assert_ne!(
        done_res.body["status"], "ok",
        "unreviewed assigned work must not close"
    );
    let store = PersonaStore::open_readonly(&store_dir).unwrap().unwrap();
    assert_eq!(
        store
            .get_by_id("ag_222222222222")
            .unwrap()
            .unwrap()
            .total_coins,
        0
    );
    drop(store);

    // Supervised ticket: real ag_111111111111 supervisor MUST be recognized via Runner::participant()!
    let sup_t = human
        .call(
            "todo.create",
            json!({"title": "Supervised Work", "priority": "high", "supervisor": "ag_111111111111"}),
            Some(false),
        )
        .unwrap();
    let tid = sup_t.body["data"]["issue"]["id"].as_i64().unwrap();
    worker
        .call(
            "todo.update",
            json!({"id": tid, "action": "assign", "note": "ag_222222222222"}),
            Some(false),
        )
        .unwrap();
    // Worker cannot mark Done directly.
    let blocked = worker
        .call(
            "todo.update",
            json!({"id": tid, "action": "state", "state": "Done", "accomplishment": "nope"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(
        blocked.body["error"]["code"],
        "supervised_ticket_requires_supervisor_review"
    );
    // Bound supervisor (authenticated solely via run_id -> active lease -> participant().persona_id!) CAN approve!
    let approved = sup
        .call(
            "todo.update",
            json!({"id": tid, "action": "state", "state": "Done", "review_score":4, "submission_rev":"verified-sha", "note":"Verified clean patch and regression coverage."}),
            Some(false),
        )
        .unwrap();
    assert_eq!(
        approved.body["status"], "ok",
        "supervisor lockout: {approved:?}"
    );
    assert!(approved.body["data"].get("coin_award").is_none());
    let store = PersonaStore::open_readonly(&store_dir).unwrap().unwrap();
    assert_eq!(
        store
            .get_by_id("ag_222222222222")
            .unwrap()
            .unwrap()
            .total_coins,
        10
    );
}

#[test]
fn lease_lifecycle_release_sibling_codex_thread_and_dead_pid_reclamation() {
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path();
    let live_pid = std::process::id() as i32;

    // Seed persona with 20 coins and bind two sibling runs under ONE CODEX_THREAD_ID.
    let (p1, _) = claim_or_reincarnate_on_launch_with_pid(
        store_dir,
        "111111111111",
        "node_local",
        Some("sibling_hero"),
        Some("codex-thread-shared"),
        None,
        Some(live_pid),
        Some(1),
    )
    .unwrap();
    {
        let store = PersonaStore::open(store_dir, false).unwrap();
        store
            .db
            .execute(
                "UPDATE personas SET total_coins=20,evaluated_tickets=1 WHERE persona_id=?1",
                [&p1.persona_id],
            )
            .unwrap();
    }
    let (p2, reinc2) = claim_or_reincarnate_on_launch_with_pid(
        store_dir,
        "222222222222",
        "node_local",
        None,
        Some("codex-thread-shared"),
        None,
        Some(live_pid),
        Some(2),
    )
    .unwrap();
    assert!(!reinc2);
    assert_eq!(p1.persona_id, p2.persona_id);

    // Release FIRST sibling: persona MUST remain Active and thread lock MUST still hold!
    {
        let store = PersonaStore::open(store_dir, false).unwrap();
        store
            .transaction(|| store.release_lease("111111111111"))
            .unwrap();
        assert_eq!(
            store
                .lookup_lease_by_thread("codex-thread-shared")
                .unwrap()
                .as_deref(),
            Some(p1.persona_id.as_str())
        );
        assert_eq!(
            store.get_by_id(&p1.persona_id).unwrap().unwrap().status,
            PersonaStatus::Active
        );
    }
    // A 3rd sibling joining while 2nd is still active MUST still join the same persona!
    let (p3, reinc3) = claim_or_reincarnate_on_launch_with_pid(
        store_dir,
        "333333333333",
        "node_local",
        None,
        Some("codex-thread-shared"),
        None,
        Some(live_pid),
        Some(3),
    )
    .unwrap();
    assert!(!reinc3);
    assert_eq!(p3.persona_id, p1.persona_id);

    // Release remaining siblings -> thread lock clears AND persona transitions Active -> Eligible!
    {
        let store = PersonaStore::open(store_dir, false).unwrap();
        store
            .transaction(|| {
                store.release_lease("222222222222")?;
                store.release_lease("333333333333")
            })
            .unwrap();
        assert!(store
            .lookup_lease_by_thread("codex-thread-shared")
            .unwrap()
            .is_none());
        assert_eq!(
            store.get_by_id(&p1.persona_id).unwrap().unwrap().status,
            PersonaStatus::Eligible
        );
    }

    // Bind persona with a dead PID (unallocated high PID -> ESRCH), then launch a new run:
    // dead-PID reclamation MUST automatically free the lease and allow a return without debiting coins!
    {
        let store = PersonaStore::open(store_dir, false).unwrap();
        store
            .transaction(|| {
                store.bind_active_lease_with_pid(
                    "444444444444",
                    &p1.persona_id,
                    "node_local",
                    Some("stale-thread"),
                    Some(999_999_999),
                )
            })
            .unwrap();
    }
    let (reinc, did_reinc) = claim_or_reincarnate_on_launch_with_pid(
        store_dir,
        "555555555555",
        "node_local",
        None,
        None,
        None,
        Some(live_pid),
        Some(7),
    )
    .unwrap();
    assert!(
        did_reinc,
        "dead-PID lease should be reclaimed so persona can reincarnate"
    );
    assert_eq!(reinc.persona_id, p1.persona_id);
    assert_eq!(reinc.total_coins, 20);
    assert_eq!(reinc.reincarnations, 0);

    // Release 555555555555 so p1 becomes Eligible, then attempt a launch that FAILS
    // inside `publish(...)`: coins MUST remain unchanged and ZERO leases may be stranded!
    {
        let store = PersonaStore::open(store_dir, false).unwrap();
        store
            .transaction(|| store.release_lease("555555555555"))
            .unwrap();
        assert_eq!(
            store.get_by_id(&p1.persona_id).unwrap().unwrap().status,
            PersonaStatus::Eligible
        );
    }
    let proj_dir = tmp.path().join("proj_launch_fail");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut host = make_human_host(store_dir, &proj_dir);
    let plan = LaunchPlan::new(LaunchMode::Pty, vec!["codex".into(), "--help".into()]);
    assert!(
        host.launch(plan).is_err(),
        "launch without worker should fail"
    );
    let store = PersonaStore::open_readonly(store_dir).unwrap().unwrap();
    let after_fail = store.get_by_id(&p1.persona_id).unwrap().unwrap();
    assert_eq!(
        after_fail.total_coins, 20,
        "failed launch must NEVER debit reincarnation coins"
    );
    assert_eq!(
        after_fail.status,
        PersonaStatus::Eligible,
        "failed launch must NEVER strand an active lease"
    );
}

#[test]
fn readonly_endpoints_create_zero_files_and_concurrent_readers_writers_never_hit_sqlite_busy() {
    // 1. Empty store: persona.leaderboard & persona.dossier MUST NOT create personas/ or .sqlite.lock!
    let empty_tmp = TempDir::new().unwrap();
    let empty_store = empty_tmp.path().join("store");
    let proj_dir = empty_tmp.path().join("proj");
    std::fs::create_dir_all(&empty_store).unwrap();
    std::fs::create_dir_all(&proj_dir).unwrap();
    let mut host = make_human_host(&empty_store, &proj_dir);
    let lb = host
        .call("persona.leaderboard", json!({}), Some(false))
        .unwrap();
    assert_eq!(lb.body["status"], "ok");
    assert_eq!(lb.body["data"]["leaderboard"], json!([]));
    let dos = host
        .call(
            "persona.dossier",
            json!({"search": "anything"}),
            Some(false),
        )
        .unwrap();
    assert_eq!(dos.body["status"], "ok");
    assert!(
        !empty_store.join("personas").exists(),
        "read-only leaderboard/dossier must NEVER create personas/ or ledger.sqlite.lock"
    );

    // 2. Concurrent readers (`read_only_help_card`, `open_readonly`) + writers (formal review projection, `record_self_note`)
    let tmp = TempDir::new().unwrap();
    let sdir = Arc::new(tmp.path().to_path_buf());
    {
        let store = PersonaStore::open(&sdir, true).unwrap();
        store
            .create_persona("ag_777777777777", "concurrent_ace", "account:501")
            .unwrap();
        store
            .bind_active_lease("abcdef123456", "ag_777777777777", "local", None)
            .unwrap();
    }

    let barrier = Arc::new(Barrier::new(6));
    let mut handles = Vec::new();
    for w in 0..2 {
        let d = Arc::clone(&sdir);
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            for i in 0..25 {
                let store = PersonaStore::open(&d, false).unwrap();
                store.transaction(|| {
                    store.apply_review_payload(&json!({"review_uid":format!("writer-{w}-{i}"),"origin_ticket_id":format!("test:{w}-{i}"),"target_root_id":"ag_777777777777","attempt_epoch":0,"submission_rev":"rev","score":4,"note":"Verified concurrent test event", "ts_ms":1000+w*25+i,"origin_store_id":"test","origin_seq":1+w*25+i,"project_id":"git:p"}))
                }).expect("review writer must never hit SQLITE_BUSY");
                store
                    .record_self_note("git:p", "ag_777777777777", &format!("note {w}:{i}"), "ag_777777777777")
                    .expect("self-note writer must never hit SQLITE_BUSY");
            }
        }));
    }
    for _ in 0..4 {
        let d = Arc::clone(&sdir);
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            for _ in 0..40 {
                let card = read_only_help_card(&d, Some("abcdef123456"), None, Some("git:p"));
                assert!(
                    card.is_some(),
                    "read_only_help_card must succeed under concurrent writes"
                );
                let ro = PersonaStore::open_readonly(&d).unwrap().unwrap();
                let rows = ro.leaderboard(false, false, false, 10).unwrap();
                assert_eq!(rows.len(), 1);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    let final_ro = PersonaStore::open_readonly(&sdir).unwrap().unwrap();
    assert_eq!(
        final_ro
            .get_by_id("ag_777777777777")
            .unwrap()
            .unwrap()
            .total_coins,
        500
    );
}
