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
