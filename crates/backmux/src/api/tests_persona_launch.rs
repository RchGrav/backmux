//! Explicit persona launch failures and ticket-bound supervisor authorization.
use super::*;
use crate::api::{CallerScope, Config, Host, ProcessObservation};
use crate::personas::store::PersonaStore;
use tempfile::TempDir;

fn config(
    store: &std::path::Path,
    project: &std::path::Path,
    actor: Option<ProcessObservation>,
) -> Config {
    Config {
        store_dir: store.to_path_buf(),
        session_id: "persona-launch-test".into(),
        control: true,
        caller: CallerScope {
            operator: actor.is_none(),
            local_account: actor.is_none(),
            cwd: Some(project.to_path_buf()),
            test_process: actor,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn make_proc_obs(run_id: &str, name: &str) -> ProcessObservation {
    serde_json::from_value(json!({
        "id": run_id, "store": "0123456789abcdef", "name": name,
        "state": "running", "type": "pty", "records_exit": true,
        "auto_remove": false, "console": true, "pid": std::process::id(),
    }))
    .unwrap()
}

fn fixture() -> (TempDir, std::path::PathBuf, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let store = tmp.path().join("store");
    let project = tmp.path().join("project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    std::fs::create_dir_all(&store).unwrap();
    (tmp, store, project)
}

fn explicit_plan(selector: &str) -> LaunchPlan {
    let mut plan = LaunchPlan::new(LaunchMode::Pty, vec!["codex".into()]);
    plan.env
        .insert("BACKMUX_PERSONA_ID".into(), selector.into());
    plan
}

#[test]
fn authorized_invalid_or_conflicting_persona_stops_before_publish() {
    let (_tmp, store, project) = fixture();
    let cfg = config(&store, &project, None);
    let runner = Runner::new(&cfg, None);
    let error = runner
        .launch(explicit_plan("missing_persona"), None)
        .unwrap_err();
    assert_eq!(error.body["error"]["code"], "persona_launch_failed");
    assert!(error.body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Unknown persona"));
    {
        let ledger = PersonaStore::open(&store, true).unwrap();
        ledger
            .create_persona("ag_111111111111", "busy_persona", "seed")
            .unwrap();
        ledger
            .bind_active_lease_with_pid(
                "1111aaaabbbb",
                "ag_111111111111",
                "node",
                None,
                Some(std::process::id() as i32),
            )
            .unwrap();
    }
    let error = runner
        .launch(explicit_plan("busy_persona"), None)
        .unwrap_err();
    assert_eq!(error.body["error"]["code"], "persona_launch_failed");
    assert!(error.body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("persona_lease_conflict"));
    let ledger = PersonaStore::open(&store, false).unwrap();
    assert_eq!(
        ledger
            .resolve_active_run("1111aaaabbbb")
            .unwrap()
            .unwrap()
            .display_name,
        "busy_persona"
    );
}

#[test]
fn bound_supervisor_can_select_persona_but_unrelated_worker_cannot() {
    let (_tmp, store, project) = fixture();
    let human_cfg = config(&store, &project, None);
    let mut human = Host::open(human_cfg).unwrap();
    let created = human
        .call(
            "todo.create",
            json!({"title":"Supervised launch", "supervisor":"d33946cab78e"}),
            None,
        )
        .unwrap();
    let issue = created.body["data"]["issue"]["id"].as_i64().unwrap();
    {
        let ledger = PersonaStore::open(&store, true).unwrap();
        ledger
            .create_persona("ag_111111111111", "chosen_persona", "seed")
            .unwrap();
    }
    let sup_cfg = config(
        &store,
        &project,
        Some(make_proc_obs("d33946cab78e", "square_earth")),
    );
    let sup = Runner::new(&sup_cfg, None);
    let mut plan = explicit_plan("chosen_persona");
    plan.env.insert("BACKMUX_TODO_ID".into(), issue.to_string());
    plan.env
        .insert("BACKMUX_PROJECT_ROOT".into(), project.display().to_string());
    assert_eq!(
        sup.extract_persona_launch_meta(&plan)
            .unwrap()
            .explicit_persona
            .as_deref(),
        Some("chosen_persona")
    );
    let reservation = sup.prepare_persona_launch_plan(&mut plan).unwrap().unwrap();
    assert_eq!(reservation.account.display_name, "chosen_persona");
    sup.rollback_persona_after_failed_launch(reservation);
    let worker_cfg = config(
        &store,
        &project,
        Some(make_proc_obs("aabbccddeeff", "worker")),
    );
    let worker = Runner::new(&worker_cfg, None);
    assert!(worker
        .extract_persona_launch_meta(&plan)
        .unwrap()
        .explicit_persona
        .is_none());
    plan.env.remove("BACKMUX_TODO_ID");
    assert!(sup
        .extract_persona_launch_meta(&plan)
        .unwrap()
        .explicit_persona
        .is_none());
}
