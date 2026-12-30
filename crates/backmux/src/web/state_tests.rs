//! Persistence permissions and process identity regressions.
use super::*;
use std::os::unix::fs::PermissionsExt;

#[test]
fn stale_status_rejects_dead_pid_and_unmatched_managed_execution() {
    let dir = tempfile::tempdir().unwrap();
    let mut status = WebStatusFile {
        running: true,
        pid: Some(u32::MAX),
        ..Default::default()
    };
    let tracker = StatusTracker::new(dir.path(), status.clone());
    tracker.update(|_| {});
    assert!(!read_live_status(dir.path()).running);
    assert!(detect_stale_status(dir.path())
        .unwrap()
        .contains("exited PID"));
    status.pid = Some(std::process::id());
    status.execution = Some(crate::api::ExecutionRef {
        process: crate::api::ProcessRef::try_from("1".repeat(12)).unwrap(),
        store: crate::api::StoreRef::try_from("2".repeat(16)).unwrap(),
        id: crate::api::ExecutionId::try_from("3".repeat(32)).unwrap(),
    });
    tracker.update(|s| *s = status);
    assert!(!read_live_status(dir.path()).running);
    assert!(detect_stale_status(dir.path())
        .unwrap()
        .contains("previous execution"));
}

#[test]
fn persists_private_config_and_status_without_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = WebConfigFile {
        mode: WebMode::ReverseProxy,
        local_enabled: Some(true),
        proxy_enabled: Some(true),
        remote_enabled: Some(false),
        domains: vec!["todo.example.com".into()],
        proxy_protocol: true,
        trusted_proxies: vec!["127.0.0.1".into()],
        ..Default::default()
    };
    cfg.validate().unwrap();
    let cfg_path = cfg.save(dir.path()).unwrap();
    assert_eq!(
        std::fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let loaded = WebConfigFile::load(dir.path());
    assert_eq!(loaded.mode, WebMode::ReverseProxy);
    assert_eq!(loaded.domains, vec!["todo.example.com"]);
    let args = loaded.to_cli_args(None);
    assert!(args.contains(&"--proxy-protocol".to_string()));
    assert!(args.contains(&"--local-http".to_string()));
    assert!(args.contains(&"--proxy-http".to_string()));
    assert!(args.contains(&"--trusted-proxy".to_string()));

    let tracker = StatusTracker::new(
        dir.path(),
        WebStatusFile {
            pid: Some(u32::MAX - 1),
            running: true,
            operator_token_path: Some("/tmp/operator.token".into()),
            ..Default::default()
        },
    );
    tracker.update(|_| {});
    let st_path = status_path(dir.path());
    assert_eq!(
        std::fs::metadata(&st_path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let text = std::fs::read_to_string(&st_path).unwrap();
    assert!(!text.contains("operator_token="));
    assert!(!read_live_status(dir.path()).running);
}
