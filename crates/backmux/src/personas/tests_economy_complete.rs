//! End-to-end verification tests for Ticket `#160` (Part 1 & Part 2):
//! 1. Shell-hosted & universal 47-harness launch reincarnation (`BACKMUX_PERSONA_ID`,
//!    `BACKMUX_PERSONA_WORKSPACE`, reincarnated pane name, briefing file).
//! 2. Welcome-back earned identity briefing (`format_welcome_briefing`, `todo/workflow.rs`,
//!    `persona.dossier --brief`, strict cross-project self-note isolation).
use super::briefing::{build_persona_card, format_welcome_briefing};
use super::cli::{format_lines, parse_agents_cli};
use super::launch_claim::detect_persona_harness_launch;
use super::perks::{award_verified_coins, claim_or_reincarnate_on_launch};
use super::store::PersonaStore;
use super::{AwardKind, PersonaStatus};
use crate::api::launch::{LaunchMode, LaunchPlan, LaunchReceipt};
use crate::api::native::Runner;
use crate::api::{Config, ExecutionRef, Host, ProcessObservation, ProcessRef, ProcessState, StoreRef};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

pub(super) fn make_proc_obs(run_id: &str, name: &str) -> ProcessObservation {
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

pub(super) fn make_agent_host(store: &Path, cwd: &Path, run_id: &str, name: &str) -> Host {
    let mut cfg = Config {
        store_dir: store.to_path_buf(),
        session_id: "test".into(),
        control: true,
        ..Config::default()
    };
    cfg.caller.local_account = true;
    cfg.caller.operator = false;
    cfg.caller.cwd = Some(cwd.to_path_buf());
    cfg.caller.test_process = Some(make_proc_obs(run_id, name));
    Host::open(cfg).unwrap()
}

pub(super) fn make_human_host(store: &Path, cwd: &Path) -> Host {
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

pub(super) fn init_git_project(dir: &Path, seed: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let st = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(st.success());
    std::fs::write(dir.join("README.md"), format!("{seed}\n")).unwrap();
    for args in [
        &["add", "README.md"][..],
        &["commit", "-q", "-m", seed][..],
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

fn fake_receipt(run_id: &str) -> LaunchReceipt {
    let proc_ref: ProcessRef = serde_json::from_value(json!(run_id)).unwrap();
    let exec: ExecutionRef = serde_json::from_value(json!({
        "store": "0123456789abcdef",
        "process": run_id,
        "id": "0123456789abcdef0123456789abcdef",
    }))
    .unwrap();
    LaunchReceipt {
        execution: exec,
        mode: LaunchMode::Pty,
        run_id: proc_ref,
        pid: std::process::id() as i32,
        broker_pid: None,
        start_ns: "1000".into(),
        records_exit: true,
        auto_remove: false,
        console: true,
        split_output: false,
        system_store: false,
    }
}

#[test]
fn universal_47_harness_and_shell_hosted_launch_reincarnates_injects_env_and_renames() {
    let empty_env = BTreeMap::new();
    let all = crate::agent_registry::all_harnesses();
    assert!(all.len() >= 47, "expected >=47 curated harnesses, got {}", all.len());

    // 1. Every single one of the 47 harnesses matches both directly and inside `/bin/sh -c`.
    for h in all {
        assert!(
            detect_persona_harness_launch(&[h.bin.to_string()], &empty_env),
            "direct bin failed for {} ({})",
            h.id,
            h.bin
        );
        assert!(
            detect_persona_harness_launch(&[h.id.to_string()], &empty_env),
            "direct id failed for {}",
            h.id
        );
        let sh_argv = vec![
            "/bin/sh".into(),
            "-c".into(),
            format!("{} --version; exec /bin/zsh -i", h.bin),
        ];
        assert!(
            detect_persona_harness_launch(&sh_argv, &empty_env),
            "shell -c failed for {} ({})",
            h.id,
            h.bin
        );
    }

    // 2. Plain interactive shells and non-harness shell commands MUST NOT trigger persona claims!
    for non_agent in [
        vec!["/bin/zsh".to_string()],
        vec!["/bin/zsh".into(), "-l".into()],
        vec!["/bin/bash".into(), "-i".into()],
        vec!["/bin/sh".into(), "-c".into(), "ls -la && echo hello; exec /bin/zsh -i".into()],
        vec!["git".into(), "status".into()],
    ] {
        assert!(
            !detect_persona_harness_launch(&non_agent, &empty_env),
            "false positive on non-agent command: {non_agent:?}"
        );
    }

    // 3. `agents_panel::matrix::build_native_shell_argv` exports BACKMUX_HARNESS and triggers pre-claim!
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path().join("store");
    let proj_dir = tmp.path().join("proj");
    init_git_project(&proj_dir, "backmux-shell-launch");
    std::fs::create_dir_all(&store_dir).unwrap();

    // Seed eligible veteran `regal_fleet` with 45 coins + personal workspace.
    {
        let store = PersonaStore::open(&store_dir, true).unwrap();
        let vet = store
            .create_persona("ag_111111111111", "regal_fleet", "account:501")
            .unwrap();
        award_verified_coins(
            &store,
            &vet.persona_id,
            45,
            AwardKind::TicketCompletion,
            "git:p1",
            "Backmux",
            Some(1),
            "Eliminated redundant terminal rendering.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
        super::perks::purchase_or_get_personal_workspace(
            &store,
            &store_dir,
            &vet.persona_id,
            &vet.persona_id,
        )
        .unwrap();
    }

    let shell_argv = crate::agents_panel::matrix::build_native_shell_argv(
        &store_dir,
        &proj_dir,
        "codex",
        "codex",
        Some("o3"),
    );
    assert!(
        shell_argv.iter().any(|a| a == "BACKMUX_HARNESS=codex"),
        "expected BACKMUX_HARNESS=codex in {shell_argv:?}"
    );
    assert!(detect_persona_harness_launch(&shell_argv, &empty_env));

    let mut cfg = Config {
        store_dir: store_dir.clone(),
        session_id: "test".into(),
        control: true,
        ..Config::default()
    };
    cfg.caller.local_account = true;
    cfg.caller.operator = true;
    cfg.caller.cwd = Some(proj_dir.clone());
    let runner = Runner::new(&cfg, None);

    let mut plan = LaunchPlan::new(LaunchMode::Pty, shell_argv);
    plan.name = Some("codex".into());
    plan.cwd = Some(proj_dir.display().to_string());
    plan.env.insert("BACKMUX_NAME".into(), "codex".into());

    let res = runner
        .prepare_persona_launch_plan(&mut plan)
        .expect("persona preparation must succeed")
        .expect("shell-hosted codex launch must pre-claim/reincarnate regal_fleet");
    assert!(res.reincarnated);
    assert_eq!(res.account.persona_id, "ag_111111111111");
    assert_eq!(
        plan.env.get("BACKMUX_PERSONA_ID").map(String::as_str),
        Some("ag_111111111111")
    );
    assert_eq!(plan.name.as_deref(), Some("regal_fleet"));
    assert_eq!(
        plan.env.get("BACKMUX_NAME").map(String::as_str),
        Some("regal_fleet")
    );
    let ws_env = plan
        .env
        .get("BACKMUX_PERSONA_WORKSPACE")
        .expect("expected BACKMUX_PERSONA_WORKSPACE injected");
    assert!(Path::new(ws_env).is_dir());
    let brief_env = plan
        .env
        .get("BACKMUX_PERSONA_BRIEFING")
        .expect("expected BACKMUX_PERSONA_BRIEFING injected");
    let brief_txt = std::fs::read_to_string(brief_env).unwrap();
    assert!(brief_txt.contains("Welcome back, regal_fleet."));
    assert!(brief_txt.contains("15 coins (45 lifetime earned"));

    // Finalize onto real receipt run_id and verify active lease + balance (45 - 20 ws - 10 reentry = 15).
    let receipt = fake_receipt("a1b2c3d4e5f6");
    runner.finalize_persona_after_launch(&receipt, res);
    let ro = PersonaStore::open_readonly(&store_dir).unwrap().unwrap();
    let active = ro.resolve_active_run("a1b2c3d4e5f6").unwrap().unwrap();
    assert_eq!(active.persona_id, "ag_111111111111");
    assert_eq!(active.coin_balance, 15);
    assert_eq!(active.lifetime_earned_coins, 45);
    assert_eq!(active.status, PersonaStatus::Active);
}

#[test]
fn welcome_briefing_workflow_and_cli_enforce_global_accomplishments_and_project_note_isolation() {
    let tmp = TempDir::new().unwrap();
    let store_dir = tmp.path().join("store");
    let proj_a = tmp.path().join("ProjectA");
    let proj_b = tmp.path().join("ProjectB");
    init_git_project(&proj_a, "project-alpha-root");
    init_git_project(&proj_b, "project-beta-root");
    std::fs::create_dir_all(&store_dir).unwrap();

    let pid_a = super::resolve_current_project_id_readonly(&proj_a).unwrap();
    let pid_b = super::resolve_current_project_id_readonly(&proj_b).unwrap();
    assert_ne!(pid_a, pid_b);

    {
        let store = PersonaStore::open(&store_dir, true).unwrap();
        let fresh = store
            .create_persona("ag_000000000001", "fresh_seed", "account:501")
            .unwrap();
        let fresh_card = build_persona_card(&store, fresh, None, Some(&pid_a), Some("ProjectA"));
        let fresh_brief = format_welcome_briefing(&fresh_card, false);
        assert!(
            fresh_brief
                .contains("Welcome, fresh_seed (ag_000000000001) — new persistent agent identity.")
        );
        assert_eq!(fresh_brief.lines().count(), 3);

        let vet = store
            .create_persona("ag_222222222222", "amber_sentinel", "account:501")
            .unwrap();
        award_verified_coins(
            &store,
            &vet.persona_id,
            25,
            AwardKind::TicketCompletion,
            &pid_a,
            "ProjectA",
            Some(10),
            "Built deterministic frame delta encoder.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
        award_verified_coins(
            &store,
            &vet.persona_id,
            15,
            AwardKind::InvestigationOrIntegrity,
            &pid_b,
            "ProjectB",
            Some(12),
            "Prevented cross-project diary leakage.",
            "account:501",
            None,
            true,
            false,
        )
        .unwrap();
        store
            .record_self_note(
                &pid_a,
                &vet.persona_id,
                "SECRET_PROJ_A_NOTE: check comp_blit bounds.",
                &vet.persona_id,
            )
            .unwrap();
        store
            .record_self_note(
                &pid_b,
                &vet.persona_id,
                "SECRET_PROJ_B_NOTE: audit peer_mesh framing.",
                &vet.persona_id,
            )
            .unwrap();
    }

    let (reinc, did_reinc) = claim_or_reincarnate_on_launch(
        &store_dir,
        "feedface1234",
        "node_local",
        None,
        None,
        None,
        Some(1),
    )
    .unwrap();
    assert!(did_reinc);
    assert_eq!(reinc.display_name, "amber_sentinel");

    // 1. CLI `dossier --self --brief` inside Project A shows BOTH accomplishments, ONLY Project A note!
    let mut host_a = make_agent_host(&store_dir, &proj_a, "feedface1234", "amber_sentinel");
    let req = parse_agents_cli(&["dossier".into(), "--self".into(), "--brief".into()]).unwrap();
    let rep_a = host_a.call(&req.method, req.params.clone(), Some(false)).unwrap();
    let text_a = format_lines(&rep_a.body).join("\n");
    assert!(text_a.contains("Welcome back, amber_sentinel."), "{text_a}");
    assert!(text_a.contains("30 coins (40 lifetime earned · 0 gifted)"), "{text_a}");
    assert!(text_a.contains("Built deterministic frame delta encoder."), "{text_a}");
    assert!(text_a.contains("Prevented cross-project diary leakage."), "{text_a}");
    assert!(text_a.contains("SECRET_PROJ_A_NOTE"), "{text_a}");
    assert!(!text_a.contains("SECRET_PROJ_B_NOTE"), "Project B note leaked into Project A: {text_a}");

    // 2. Todo workflow prompt preview in Project B for ticket assigned to amber_sentinel:
    //    MUST include global accomplishments from A & B, Project B's note, and ZERO Project A notes!
    let mut human_b = make_human_host(&store_dir, &proj_b);
    let created = human_b
        .call("todo.create", json!({"title": "Optimize peer sync"}), Some(false))
        .unwrap();
    let tid = created.body["data"]["issue"]["id"].as_i64().unwrap();
    human_b
        .call(
            "todo.update",
            json!({"id": tid, "action": "assign", "note": "amber_sentinel"}),
            Some(false),
        )
        .unwrap();
    let preview = human_b
        .call("todo.preview", json!({"id": tid, "workflow": "builtin"}), Some(false))
        .unwrap();
    let prompt_b = preview.body["data"]["prompt"].as_str().unwrap();
    assert!(prompt_b.contains("Welcome back, amber_sentinel."), "{prompt_b}");
    assert!(prompt_b.contains("Built deterministic frame delta encoder."), "{prompt_b}");
    assert!(prompt_b.contains("Prevented cross-project diary leakage."), "{prompt_b}");
    assert!(prompt_b.contains("SECRET_PROJ_B_NOTE"), "{prompt_b}");
    assert!(
        !prompt_b.contains("SECRET_PROJ_A_NOTE"),
        "Project A note leaked into Project B workflow prompt: {prompt_b}"
    );
}
