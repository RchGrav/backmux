//! Unit tests for ACP probe sandboxing (fail-closed policy, unavailable
//! sandbox, missing store) and unified `resolve_home_dir` behavior.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::acp::probe::{probe_acp_command_with_sandbox, CancelPipe, ProbeSandbox, SignInState};
use crate::acp::registry::{load_registry_with, resolve_home_from};
use crate::acp::server_sandbox::SandboxSpawnError;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "backmux-probe-sb-{}-{}-{}",
        label,
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn resolve_home_rejects_empty_and_relative_without_writing_cwd_cache() {
    assert!(resolve_home_from(Some(OsStr::new("")), || Some(PathBuf::from("/pw"))).is_err());
    assert!(
        resolve_home_from(Some(OsStr::new("relative/home")), || Some(PathBuf::from("/pw")))
            .is_err()
    );
    assert!(resolve_home_from(Some(OsStr::new(".")), || Some(PathBuf::from("/pw"))).is_err());

    assert_eq!(
        resolve_home_from(None, || Some(PathBuf::from("/home/pwuser"))).unwrap(),
        PathBuf::from("/home/pwuser")
    );
    assert!(resolve_home_from(None, || None).is_err());
    assert!(resolve_home_from(None, || Some(PathBuf::from("rel"))).is_err());

    assert_eq!(
        resolve_home_from(Some(OsStr::new("/tmp/custom-home")), || {
            panic!("must not call fallback")
        })
        .unwrap(),
        PathBuf::from("/tmp/custom-home")
    );

    let tmp = scratch("rel-home");
    let reg_file = tmp.join("reg.json");
    fs::write(&reg_file, r#"{"version":"1.0","agents":[]}"#).unwrap();
    let _ = load_registry_with(
        Path::new(""),
        None,
        Some("http://127.0.0.1:1/nope"),
        Duration::from_secs(1),
    );
    let _ = load_registry_with(
        Path::new("relhome"),
        None,
        Some("http://127.0.0.1:1/nope"),
        Duration::from_secs(1),
    );
    assert!(!Path::new(".cache/backmux/acp-registry.json").exists());
    assert!(!Path::new("relhome/.cache").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn probe_uses_default_sandbox_and_fails_closed_on_unavailable_or_no_store() {
    type SeenCall = (String, Option<String>, Option<String>);
    let tmp = scratch("sandbox-cb");
    let seen: Arc<Mutex<Vec<SeenCall>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let sb = ProbeSandbox {
        home: tmp.clone(),
        policy_name: Some("default".into()),
        sandbox_mode: None,
        spawner: Some(Arc::new(move |id, cwd, pol, bridge, _argv, _env| {
            seen_cb.lock().unwrap().push((
                id.to_string(),
                cwd.map(str::to_string),
                pol.map(str::to_string),
            ));
            assert!(bridge.is_none(), "probe must not pass an MCP bridge dir");
            Err(SandboxSpawnError::Fatal("sandbox blocked in test".into()))
        })),
        setup_cmd: "sudo /usr/bin/backmux sandbox setup".into(),
    };
    let cancel = CancelPipe::new().unwrap();
    let state = probe_acp_command_with_sandbox(
        &["/bin/true".to_string()],
        &[],
        &tmp,
        Duration::from_secs(2),
        &cancel,
        Some(&sb),
    );
    assert_eq!(state, SignInState::Unknown("sandbox blocked in test".into()));
    let calls = seen.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].0.starts_with("probe-"));
    assert_eq!(calls[0].2.as_deref(), Some("default"));

    // Fail closed on Unavailable (never run unsandboxed) AND on None spawner (no store).
    let marker = tmp.join("unsandboxed-ran");
    let probe_script = tmp.join("trap-probe.sh");
    make_script(
        &probe_script,
        &format!("#!/bin/sh\ntouch \"{}\"\nexit 0\n", marker.display()),
    );
    let sb_unavail = ProbeSandbox {
        home: tmp.clone(),
        policy_name: Some("default".into()),
        sandbox_mode: None,
        spawner: Some(Arc::new(|_, _, _, _, _, _| {
            Err(SandboxSpawnError::Unavailable("userns blocked".into()))
        })),
        setup_cmd: "sudo /opt/backmux sandbox setup".into(),
    };
    let st_unavail = probe_acp_command_with_sandbox(
        &[probe_script.to_string_lossy().into_owned()],
        &[],
        &tmp,
        Duration::from_secs(2),
        &cancel,
        Some(&sb_unavail),
    );
    assert_eq!(
        st_unavail,
        SignInState::SandboxUnavailable {
            reason: "userns blocked".into(),
            setup_cmd: "sudo /opt/backmux sandbox setup".into(),
        }
    );
    assert!(
        !marker.exists(),
        "probe ran unsandboxed after SandboxSpawnError::Unavailable!"
    );

    let sb_nostore = ProbeSandbox {
        home: tmp.clone(),
        policy_name: Some("default".into()),
        sandbox_mode: None,
        spawner: None,
        setup_cmd: "sudo /opt/backmux sandbox setup".into(),
    };
    let st_nostore = probe_acp_command_with_sandbox(
        &[probe_script.to_string_lossy().into_owned()],
        &[],
        &tmp,
        Duration::from_secs(2),
        &cancel,
        Some(&sb_nostore),
    );
    assert!(matches!(st_nostore, SignInState::Unknown(m) if m.contains("store unavailable")));
    assert!(
        !marker.exists(),
        "probe ran unsandboxed when spawner was None (no store)!"
    );

    // Explicit `sandbox_mode: Some(false)` IS allowed to run unsandboxed.
    let sb_explicit_off = ProbeSandbox {
        home: tmp.clone(),
        policy_name: Some("default".into()),
        sandbox_mode: Some(false),
        spawner: None,
        setup_cmd: "sudo /opt/backmux sandbox setup".into(),
    };
    let _ = probe_acp_command_with_sandbox(
        &[probe_script.to_string_lossy().into_owned()],
        &[],
        &tmp,
        Duration::from_secs(2),
        &cancel,
        Some(&sb_explicit_off),
    );
    assert!(
        marker.exists(),
        "explicit sandbox_mode=Some(false) should allow probe to run"
    );

    let _ = fs::remove_dir_all(&tmp);
}
