use super::*;
use crate::vault::Vault;
use std::os::fd::BorrowedFd;

const TEST_VAULT_SECRET: &str = "vault-secret-machine-token-9876";

fn fake_machine_service(
    action: &api::MachineAction,
    _wake: Option<BorrowedFd<'_>>,
    _admit: &dyn Fn() -> bool,
) -> (api::MachineReceipt, Option<String>) {
    match action {
        api::MachineAction::List => (
            api::MachineReceipt {
                machines: vec![api::Machine {
                    machine: format!("box-{TEST_VAULT_SECRET}"),
                    command: "ssh private-host.invalid".into(),
                    color: "blue".into(),
                    cached_probe: Some(api::CachedProbe {
                        system: format!("linux-{TEST_VAULT_SECRET}"),
                        arch: format!("arm64-{TEST_VAULT_SECRET}"),
                        protocol: 1,
                        installed: true,
                    }),
                    link_enabled: true,
                    link_status: Some(format!("connected-{TEST_VAULT_SECRET}")),
                }],
                ..Default::default()
            },
            None,
        ),
        _ => (api::MachineReceipt::default(), Some("unexpected action".into())),
    }
}

fn test_web_state(store: &std::path::Path, project: &std::path::Path) -> WebState {
    let (auth, _, _) = AuthStore::load_or_create(store, None, None).unwrap();
    let events = EventHub::new();
    let status = super::super::state::StatusTracker::new(
        store,
        super::super::state::WebStatusFile::default(),
    );
    WebState::new(
        store.to_path_buf(),
        project.to_path_buf(),
        auth,
        events,
        false,
        Vec::new(),
        false,
        status,
        Arc::new(tokio::sync::Notify::new()),
    )
}

#[test]
fn remote_list_masks_vault_secrets_and_rejects_extra_args() {
    let _ = api::install_machine_service(fake_machine_service);

    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let project = dir.path().join("proj");
    std::fs::create_dir_all(&store).unwrap();
    std::fs::create_dir_all(&project).unwrap();

    let mut vault = Vault::open(store.join("vault")).unwrap();
    vault.set("REMOTE_TAG", TEST_VAULT_SECRET).unwrap();

    let state = test_web_state(&store, &project);

    // Non-empty arguments must be rejected.
    let bad = state.call_action(Role::Viewer, "remote.list", json!({"extra": true}), None);
    assert_eq!(bad.unwrap_err().0, StatusCode::BAD_REQUEST);

    // Viewer call succeeds, strips launch command, and masks vault secrets across all fields.
    let (body, img) = state
        .call_action(Role::Viewer, "remote.list", json!({}), None)
        .unwrap();
    assert!(img.is_none());
    let rows = body["data"]["machines"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let serialized = body.to_string();
    assert!(
        !serialized.contains(TEST_VAULT_SECRET),
        "remote.list leaked unmasked vault secret: {serialized}"
    );
    assert!(
        !serialized.contains("private-host.invalid"),
        "remote.list leaked launch command: {serialized}"
    );
    assert!(
        rows[0]["machine"].as_str().unwrap_or("").starts_with("box-"),
        "expected masked machine name prefix, got: {}",
        rows[0]["machine"]
    );
    assert!(
        rows[0]["link_status"].as_str().unwrap_or("").starts_with("connected-"),
        "expected masked link_status prefix, got: {}",
        rows[0]["link_status"]
    );
}

#[cfg(feature = "ai")]
#[test]
fn web_project_targeting_isolates_projects_and_rejects_unregistered_traversal() {
    use std::os::unix::fs::DirBuilderExt;

    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("store");
    let proj_a = dir.path().join("proj_a");
    let proj_b = dir.path().join("proj_b");
    let outside = dir.path().join("unregistered_secret_repo");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(store.join("tasks"))
        .unwrap();
    for p in [&proj_a, &proj_b, &outside] {
        std::fs::create_dir_all(p.join(".git")).unwrap();
    }

    let state = test_web_state(&store, &proj_a);
    let orig_root = state.project_root.clone();

    // Viewer cannot call project.add, but can call project.list & persona.leaderboard.
    let v_add = state.call_action(
        Role::Viewer,
        "project.add",
        json!({ "path": proj_b.to_string_lossy() }),
        None,
    );
    assert_eq!(v_add.unwrap_err().0, StatusCode::FORBIDDEN);

    let (lb_body, _) = state
        .call_action(Role::Viewer, "persona.leaderboard", json!({ "all": true }), None)
        .unwrap();
    assert_eq!(lb_body["status"], "ok");

    // Unregistered project path or traversal in /api/action is strictly rejected with FORBIDDEN.
    for bad_sel in [
        outside.to_string_lossy().into_owned(),
        format!("{}/../unregistered_secret_repo", proj_a.display()),
        "unregistered_secret_repo".to_string(),
    ] {
        let res = state.call_action(
            Role::Operator,
            "todo.list",
            json!({ "state": "all", "project": bad_sel }),
            None,
        );
        assert_eq!(
            res.unwrap_err().0,
            StatusCode::FORBIDDEN,
            "must reject unregistered project selector"
        );
    }

    // Create a ticket in default Project A.
    let (ca, _) = state
        .call_action(
            Role::Operator,
            "todo.create",
            json!({ "title": "Ticket in Project A" }),
            None,
        )
        .unwrap();
    assert_eq!(ca["status"], "ok");

    // Operator registers Project B via project.add.
    let (added, _) = state
        .call_action(
            Role::Operator,
            "project.add",
            json!({ "path": proj_b.to_string_lossy() }),
            None,
        )
        .unwrap();
    assert_eq!(added["status"], "ok");
    let pid_b = added["data"]["project"]["project_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Querying Project B shows 0 tickets; creating in Project B stays isolated from Project A.
    let (lsb0, _) = state
        .call_action_for_project(
            Role::Viewer,
            "todo.list",
            json!({ "state": "all" }),
            None,
            Some(&pid_b),
        )
        .unwrap();
    assert_eq!(lsb0["data"]["issues"].as_array().unwrap().len(), 0);

    let (cb, _) = state
        .call_action(
            Role::Operator,
            "todo.create",
            json!({ "title": "Ticket in Project B", "project": "proj_b" }),
            None,
        )
        .unwrap();
    assert_eq!(cb["status"], "ok");

    // WebState.project_root was NOT mutated globally; default tab still sees Project A only!
    assert_eq!(state.project_root, orig_root);
    let (lsa, _) = state
        .call_action(Role::Viewer, "todo.list", json!({ "state": "all" }), None)
        .unwrap();
    let issues_a = lsa["data"]["issues"].as_array().unwrap();
    assert_eq!(issues_a.len(), 1);
    assert_eq!(issues_a[0]["title"], "Ticket in Project A");

    // Project B tab simultaneously sees Project B's ticket.
    let (lsb1, _) = state
        .call_action(
            Role::Viewer,
            "todo.list",
            json!({ "state": "all", "project": pid_b }),
            None,
        )
        .unwrap();
    let issues_b = lsb1["data"]["issues"].as_array().unwrap();
    assert_eq!(issues_b.len(), 1);
    assert_eq!(issues_b[0]["title"], "Ticket in Project B");

    // project.current with project override returns Project B without breaking schema validation.
    let (cur_b, _) = state
        .call_action(
            Role::Viewer,
            "project.current",
            json!({ "project": "proj_b" }),
            None,
        )
        .unwrap();
    assert_eq!(cur_b["status"], "ok");
    assert_eq!(cur_b["data"]["display_name"], "proj_b");
}
