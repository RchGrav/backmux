use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::acp::discover::discover_and_probe_with;
use crate::acp::probe::{probe_acp_command, CancelPipe, SignInState};
use crate::vault::Vault;

static SEQ: AtomicU64 = AtomicU64::new(0);

fn scratch(tag: &str) -> PathBuf {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bm-probe-{tag}-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_script(path: &Path, body: &str) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn probes_auth_status_signed_in_and_signed_out() {
    let tmp = scratch("auth-status");
    let script = tmp.join("agent.py");
    make_script(
        &script,
        r#"#!/usr/bin/env python3
import json, os, sys
mode = os.environ.get("MODE", "in")
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        out = {
            "jsonrpc": "2.0", "id": rid,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"auth": {"status": True}},
                "authMethods": [{"id": "login", "name": "Login", "type": "terminal", "args": ["login"]}],
            },
        }
    elif m == "auth/status":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"authenticated": mode == "in"}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
"#,
    );

    let cancel = CancelPipe::new().unwrap();
    let argv = vec![script.to_string_lossy().into_owned()];

    let st_in = probe_acp_command(
        &argv,
        &[("MODE".into(), "in".into())],
        &tmp,
        Duration::from_secs(3),
        &cancel,
    );
    assert_eq!(st_in, SignInState::SignedIn);

    let st_out = probe_acp_command(
        &argv,
        &[("MODE".into(), "out".into())],
        &tmp,
        Duration::from_secs(3),
        &cancel,
    );
    match st_out {
        SignInState::SignedOut { auth_methods } => {
            assert_eq!(auth_methods.len(), 1);
            assert_eq!(auth_methods[0].kind, "terminal");
            assert_eq!(auth_methods[0].args, vec!["login"]);
        }
        other => panic!("expected SignedOut, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn probes_session_new_fallback_closes_session_cleanly() {
    let tmp = scratch("session-new");
    let script = tmp.join("agent.py");
    let closed_marker = tmp.join("closed.txt");
    make_script(
        &script,
        r#"#!/usr/bin/env python3
import json, os, sys
mode = os.environ.get("MODE", "ok")
marker = os.environ.get("CLOSED_MARKER", "")
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {}, "authMethods": []}}
    elif m == "session/new":
        if mode == "ok":
            out = {"jsonrpc": "2.0", "id": rid, "result": {"sessionId": "s1"}}
        else:
            out = {"jsonrpc": "2.0", "id": rid, "error": {"code": -32000, "message": "auth_required"}}
    elif m == "session/close":
        if marker:
            with open(marker, "w") as f:
                f.write(msg.get("params", {}).get("sessionId", ""))
        out = {"jsonrpc": "2.0", "id": rid, "result": {}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
"#,
    );

    let cancel = CancelPipe::new().unwrap();
    let argv = vec![script.to_string_lossy().into_owned()];
    assert_eq!(
        probe_acp_command(
            &argv,
            &[
                ("MODE".into(), "ok".into()),
                ("CLOSED_MARKER".into(), closed_marker.to_string_lossy().into_owned()),
            ],
            &tmp,
            Duration::from_secs(3),
            &cancel,
        ),
        SignInState::SignedIn
    );
    assert_eq!(fs::read_to_string(&closed_marker).unwrap(), "s1");

    assert!(matches!(
        probe_acp_command(&argv, &[("MODE".into(), "denied".into())], &tmp, Duration::from_secs(3), &cancel),
        SignInState::SignedOut { .. }
    ));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn broken_pipe_after_initialize_returns_unknown_without_crashing() {
    let tmp = scratch("broken-pipe");
    let script = tmp.join("close-stdin.py");
    make_script(
        &script,
        r#"#!/usr/bin/env python3
import json, os, sys, time
line = sys.stdin.readline()
msg = json.loads(line)
out = {"jsonrpc": "2.0", "id": msg.get("id"), "result": {"protocolVersion": 1, "agentCapabilities": {}}}
os.close(0)
sys.stdout.write(json.dumps(out) + "\n")
sys.stdout.flush()
time.sleep(5)
"#,
    );

    let cancel = CancelPipe::new().unwrap();
    let argv = vec![script.to_string_lossy().into_owned()];
    let res = probe_acp_command(&argv, &[], &tmp, Duration::from_secs(2), &cancel);
    // Closing stdin BEFORE flushing `initialize` guarantees the follow-up
    // `session/new` write hits EPIPE (ErrorKind::BrokenPipe).
    assert_eq!(
        res,
        SignInState::Unknown("adapter closed input".into()),
        "expected BrokenPipe handling, got {res:?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(target_os = "linux")]
fn wait_pid_dead_event(pid: i32, timeout_ms: i32) -> bool {
    // SAFETY: SYS_pidfd_open returns a pollable fd that becomes readable when `pid` exits,
    // or fails with ESRCH if the process is already gone.
    let pfd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0u32) as libc::c_int };
    if pfd < 0 {
        return std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    }
    let mut pollfd = libc::pollfd {
        fd: pfd,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
    unsafe { libc::close(pfd) };
    rc > 0
}

#[cfg(not(target_os = "linux"))]
fn wait_pid_dead_event(pid: i32, _timeout_ms: i32) -> bool {
    unsafe { libc::kill(pid, 0) != 0 }
}

#[test]
fn timeout_and_cancel_kill_entire_probe_process_group() {
    use std::ffi::CString;
    let tmp = scratch("pgid-kill");
    let fifo = tmp.join("ready.fifo");
    let c_fifo = CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

    let wrapper = tmp.join("hang.sh");
    make_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nwait\n",
            fifo.display()
        ),
    );

    let cancel = CancelPipe::new().unwrap();
    let cancel_bg = Arc::clone(&cancel);
    let fifo_bg = fifo.clone();
    let t0 = Instant::now();
    // Event-driven readiness: opening the FIFO read end blocks until the
    // wrapper has spawned `sleep 30` and written its PID, then cancels.
    let handle = thread::spawn(move || {
        let pid_str = fs::read_to_string(&fifo_bg).unwrap();
        let gpid: i32 = pid_str.trim().parse().unwrap();
        cancel_bg.cancel();
        gpid
    });

    let argv = vec![wrapper.to_string_lossy().into_owned()];
    let res = probe_acp_command(&argv, &[], &tmp, Duration::from_secs(10), &cancel);
    let gpid = handle.join().unwrap();
    let elapsed = t0.elapsed();
    assert!(matches!(res, SignInState::Unknown(ref s) if s == "cancelled"), "got {res:?}");
    assert!(elapsed < Duration::from_secs(2), "cancel took too long: {elapsed:?}");
    assert!(
        wait_pid_dead_event(gpid, 1000),
        "grandchild pid {gpid} survived probe cancellation"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn slow_probe_returns_timed_out_not_signed_out() {
    let tmp = scratch("timeout");
    let sleeper = tmp.join("slow.sh");
    make_script(&sleeper, "#!/bin/sh\nsleep 5\n");

    let cancel = CancelPipe::new().unwrap();
    let argv = vec![sleeper.to_string_lossy().into_owned()];
    let res = probe_acp_command(&argv, &[], &tmp, Duration::from_millis(80), &cancel);
    assert_eq!(res, SignInState::TimedOut);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn discover_and_probe_uses_zero_network_and_passes_vault_secrets() {
    let tmp = scratch("discover");
    let home = tmp.join("home");
    let bin = tmp.join("bin");
    let store = tmp.join("store");
    let curl_marker = tmp.join("curl-called");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&store).unwrap();

    // Fake curl and npx on PATH that leave markers if discovery ever touches the network.
    let npx_marker = tmp.join("npx-called");
    make_script(
        &bin.join("curl"),
        &format!("#!/bin/sh\necho called > '{}'\nexit 1\n", curl_marker.display()),
    );
    make_script(
        &bin.join("npx"),
        &format!("#!/bin/sh\necho called > '{}'\nexit 1\n", npx_marker.display()),
    );

    // Seed an approved npx marker for claude-acp: discovery must NOT run `npx -y`.
    let claude_approved = home.join(".cache/backmux/agents/claude-acp/0.116.0");
    fs::create_dir_all(&claude_approved).unwrap();
    fs::write(
        claude_approved.join(".approved"),
        r#"{"kind":"npx","package":"@agentclientprotocol/claude-agent-acp@0.116.0","args":[],"env":{}}"#,
    )
    .unwrap();

    // Seed vault with GEMINI_API_KEY so vault-backed sign-in is probed accurately.
    let mut vault = Vault::open(store.join("vault")).unwrap();
    vault.set("gemini-api-key", "test-vault-secret").unwrap();

    // Native `gemini` requires GEMINI_API_KEY from vault to report signed in.
    make_script(
        &bin.join("gemini"),
        r#"#!/usr/bin/env python3
import json, os, sys
if sys.argv[1:2] != ["--acp"]:
    sys.exit(2)
ok = os.environ.get("GEMINI_API_KEY") == "test-vault-secret"
for line in sys.stdin:
    msg = json.loads(line)
    m, rid = msg.get("method"), msg.get("id")
    if m == "initialize":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"auth": {"status": True}}}}
    elif m == "auth/status":
        out = {"jsonrpc": "2.0", "id": rid, "result": {"authenticated": ok}}
    else:
        continue
    sys.stdout.write(json.dumps(out) + "\n")
    sys.stdout.flush()
"#,
    );
    // `claude` CLI is on PATH with approved npx adapter -> NeedsAdapter (no npx -y run!).
    make_script(&bin.join("claude"), "#!/bin/sh\nexit 0\n");

    let cancel = CancelPipe::new().unwrap();
    let path_with_sys = format!("{}:/usr/bin:/bin", bin.display());
    let report = discover_and_probe_with(
        &home,
        &path_with_sys,
        &tmp,
        None,
        Some(&store),
        &cancel,
    );
    assert!(
        !curl_marker.exists(),
        "discovery must never invoke curl or fetch registry over the network"
    );
    assert!(
        !npx_marker.exists(),
        "discovery must never invoke npx -y"
    );
    assert_eq!(report.harnesses.len(), 2, "got {:?}", report.harnesses);
    assert_eq!(report.harnesses[0].harness_name, "gemini");
    assert_eq!(report.harnesses[0].sign_in, SignInState::SignedIn);
    // Custom Debug must mask vault secrets in probe_env.
    let dbg = format!("{:?}", report.harnesses[0]);
    assert!(!dbg.contains("test-vault-secret"), "Debug leaked secret: {dbg}");
    assert!(dbg.contains("[REDACTED]"), "expected redacted env in Debug: {dbg}");
    assert_eq!(report.harnesses[1].harness_name, "claude");
    assert_eq!(report.harnesses[1].sign_in, SignInState::NeedsAdapter);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn resolve_home_rejects_empty_and_relative_without_writing_cwd_cache() {
    use std::ffi::OsStr;
    use crate::acp::registry::{load_registry_with, resolve_home_from};

    // Empty and relative HOME are explicitly refused (never write ./.cache).
    assert!(resolve_home_from(Some(OsStr::new("")), || Some(PathBuf::from("/pw"))).is_err());
    assert!(resolve_home_from(Some(OsStr::new("relative/home")), || Some(PathBuf::from("/pw"))).is_err());
    assert!(resolve_home_from(Some(OsStr::new(".")), || Some(PathBuf::from("/pw"))).is_err());

    // Unset HOME falls back to passwd entry; refused if passwd has no absolute dir.
    assert_eq!(
        resolve_home_from(None, || Some(PathBuf::from("/home/pwuser"))).unwrap(),
        PathBuf::from("/home/pwuser")
    );
    assert!(resolve_home_from(None, || None).is_err());
    assert!(resolve_home_from(None, || Some(PathBuf::from("rel"))).is_err());

    // Absolute HOME is accepted as-is without calling passwd fallback.
    assert_eq!(
        resolve_home_from(Some(OsStr::new("/tmp/custom-home")), || panic!("must not call fallback"))
            .unwrap(),
        PathBuf::from("/tmp/custom-home")
    );

    // Passing an empty or relative home to registry loader must never create `./.cache`.
    let tmp = scratch("rel-home");
    let reg_file = tmp.join("reg.json");
    fs::write(&reg_file, r#"{"version":"1.0","agents":[]}"#).unwrap();
    let _ = load_registry_with(Path::new(""), None, Some("http://127.0.0.1:1/nope"), Duration::from_secs(1));
    let _ = load_registry_with(Path::new("relhome"), None, Some("http://127.0.0.1:1/nope"), Duration::from_secs(1));
    assert!(!Path::new(".cache/backmux/acp-registry.json").exists());
    assert!(!Path::new("relhome/.cache").exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(target_os = "linux")]
#[test]
fn timeout_kills_setsid_detached_grandchild_via_subreaper() {
    let tmp = scratch("setsid-gc");
    let pid_fifo = tmp.join("gc.fifo");
    let c_fifo = std::ffi::CString::new(pid_fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    // Probe spawns a grandchild in its own session (`setsid`) and then sleeps.
    // Plain kill(-pgid) cannot reach a new session; PR_SET_CHILD_SUBREAPER must.
    let script = tmp.join("setsid-probe.sh");
    make_script(
        &script,
        &format!(
            "#!/bin/sh\nsetsid sh -c 'echo $$ > \"{}\"; exec sleep 30' </dev/null >/dev/null 2>&1 &\nexec sleep 30\n",
            pid_fifo.display()
        ),
    );
    let cancel = CancelPipe::new().unwrap();
    let fifo_for_reader = pid_fifo.clone();
    let pid_reader = std::thread::spawn(move || {
        fs::read_to_string(&fifo_for_reader)
            .ok()
            .and_then(|s| s.trim().parse::<libc::pid_t>().ok())
    });
    let state = probe_acp_command(
        &[script.to_string_lossy().into_owned()],
        &[],
        &tmp,
        Duration::from_millis(250),
        &cancel,
    );
    assert_eq!(state, SignInState::TimedOut);
    let gc_pid = pid_reader.join().unwrap().expect("setsid grandchild pid");
    assert!(
        wait_pid_dead_event(gc_pid, 2000),
        "setsid grandchild {gc_pid} survived probe timeout!"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn probe_uses_default_sandbox_callback_and_fails_closed_on_fatal() {
    use std::sync::{Arc, Mutex};
    use crate::acp::probe::{probe_acp_command_with_sandbox, ProbeSandbox};
    use crate::acp::server_sandbox::SandboxSpawnError;

    type SeenCall = (String, Option<String>, Option<String>);
    let tmp = scratch("sandbox-cb");
    let seen: Arc<Mutex<Vec<SeenCall>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_cb = Arc::clone(&seen);
    let sb = ProbeSandbox {
        home: tmp.clone(),
        policy_name: Some("default".into()),
        sandbox_mode: None,
        spawner: Arc::new(move |id, cwd, pol, bridge, _argv, _env| {
            seen_cb.lock().unwrap().push((
                id.to_string(),
                cwd.map(str::to_string),
                pol.map(str::to_string),
            ));
            assert!(bridge.is_none(), "probe must not pass an MCP bridge dir");
            Err(SandboxSpawnError::Fatal("sandbox blocked in test".into()))
        }),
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
    let _ = fs::remove_dir_all(&tmp);
}
