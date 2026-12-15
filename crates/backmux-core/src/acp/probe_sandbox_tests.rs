//! Unit tests for ACP probe sandboxing (fail-closed policy, unavailable
//! sandbox, missing store) and unified `resolve_home_dir` behavior.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use crate::AtomicU64;
use std::sync::atomic::Ordering;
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
    assert_eq!(
        state,
        SignInState::SandboxFailed("sandbox blocked in test".into())
    );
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

#[test]
fn sandboxed_probe_drains_large_stderr_without_deadlocking() {
    use std::os::unix::io::{FromRawFd, IntoRawFd};
    use std::process::{Command, Stdio};

    use crate::acp::server_sandbox::SandboxChild;

    let tmp = scratch("stderr-drain");
    let script = tmp.join("noisy_acp.py");
    make_script(
        &script,
        r#"#!/usr/bin/env python3
import json, sys
# Emit 256 KiB (> default 64 KiB pipe buffer) on stderr before answering ACP.
sys.stderr.write("E" * 262144 + "\n")
sys.stderr.flush()
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"protocolVersion":1,"agentCapabilities":{"auth":{"status":True}}}})+"\n")
        sys.stdout.flush()
    elif m == "auth/status":
        sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":rid,"result":{"authenticated":True}})+"\n")
        sys.stdout.flush()
        break
"#,
    );
    let sb = ProbeSandbox {
        home: tmp.clone(),
        policy_name: Some("default".into()),
        sandbox_mode: Some(true),
        spawner: Some(Arc::new(|_id, cwd, _pol, _bridge, argv, _env| {
            let mut cmd = Command::new(&argv[0]);
            cmd.args(&argv[1..])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            if let Some(d) = cwd {
                cmd.current_dir(d);
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| SandboxSpawnError::Fatal(e.to_string()))?;
            let pid = child.id() as i32;
            let stdin = unsafe { std::fs::File::from_raw_fd(child.stdin.take().unwrap().into_raw_fd()) };
            let stdout = unsafe { std::fs::File::from_raw_fd(child.stdout.take().unwrap().into_raw_fd()) };
            let stderr = unsafe { std::fs::File::from_raw_fd(child.stderr.take().unwrap().into_raw_fd()) };
            Ok(SandboxChild {
                pid,
                stdin,
                stdout,
                stderr,
                life_fd: None,
            })
        })),
        setup_cmd: "sudo /usr/bin/backmux sandbox setup".into(),
    };
    let cancel = CancelPipe::new().unwrap();
    let st = probe_acp_command_with_sandbox(
        &[script.to_string_lossy().into_owned()],
        &[],
        &tmp,
        Duration::from_secs(4),
        &cancel,
        Some(&sb),
    );
    assert_eq!(st, SignInState::SignedIn);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn probe_guard_drop_does_not_hang_when_stderr_writer_stays_open() {
    use std::os::unix::io::FromRawFd;
    use std::time::Instant;

    use crate::acp::probe_io::pipe_cloexec;
    use crate::acp::probe_proc::ProbeGuard;

    let [rfd, wfd] = pipe_cloexec().unwrap();
    let stderr = unsafe { std::fs::File::from_raw_fd(rfd) };
    let _keep_open = unsafe { std::fs::File::from_raw_fd(wfd) };

    let t0 = Instant::now();
    let guard = ProbeGuard::sandboxed(-1, stderr, None);
    drop(guard);
    assert!(
        t0.elapsed() < Duration::from_millis(500),
        "ProbeGuard::drop hung waiting for stderr EOF ({:?})",
        t0.elapsed()
    );
}

#[test]
fn spawn_gate_respects_deadline_and_cancel() {
    use std::time::Instant;

    use crate::acp::probe_io::{ReadErr, SpawnGate};

    let gate = SpawnGate::new().unwrap();
    let cancel = CancelPipe::new().unwrap();
    let held = gate
        .acquire(Instant::now() + Duration::from_secs(2), &cancel)
        .unwrap();

    // Deadline expiry returns Timeout while gate is held.
    let t0 = Instant::now();
    let err = gate.acquire(Instant::now() + Duration::from_millis(60), &cancel);
    assert!(matches!(err, Err(ReadErr::Timeout)));
    assert!(t0.elapsed() < Duration::from_secs(1));

    // CancelPipe wakes immediately while gate is held.
    let c2 = CancelPipe::new().unwrap();
    c2.cancel();
    let err2 = gate.acquire(Instant::now() + Duration::from_secs(5), &c2);
    assert!(matches!(err2, Err(ReadErr::Cancelled)));

    drop(held);
    let _reacquired = gate
        .acquire(Instant::now() + Duration::from_secs(1), &cancel)
        .unwrap();
}
