//! Event-driven ACP sign-in probing.
//!
//! Probes local ACP adapters strictly through ACP (`initialize`, `auth/status`,
//! or `session/new` followed by `session/close` per `docs/acp-interface.md`
//! §7.2) and never reads harness credential files.

use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use crate::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod accounts;
pub use accounts::{agent_accounts, Account, AccountReport, AccountState};
use super::auth::{parse_auth_methods, parse_auth_status_result, supports_auth_status};
use crate::acp::policy::load_policy;
use crate::acp::probe_io::{
    read_response_for_id, set_nonblock, wait_stdout_eof, write_rpc, ReadErr, SpawnGate,
};
use crate::acp::probe_proc::{spawn_isolated_probe, ProbeGuard};
use crate::acp::protocol::{retry_v1, InitializeParams};
use crate::acp::server_sandbox::{SandboxSpawnError, SandboxSpawnFn};

pub use crate::acp::discover::{discover_and_probe_sandboxed, DiscoveredHarness, DiscoveryReport};
#[cfg(test)]
pub use crate::acp::discover::{discover_and_probe, discover_and_probe_with};
pub use crate::acp::probe_io::CancelPipe;

static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

fn acquire_spawn_gate(
    deadline: Instant,
    cancel: &CancelPipe,
) -> Result<Option<crate::acp::probe_io::SpawnGateGuard<'static>>, SignInState> {
    let gate =
        SpawnGate::global().map_err(|_| SignInState::Unknown("spawn gate unavailable".into()))?;
    gate.acquire(deadline, cancel).map(Some).map_err(|e| match e {
        ReadErr::Timeout => SignInState::TimedOut,
        ReadErr::Cancelled => SignInState::Unknown("cancelled".into()),
        ReadErr::Eof | ReadErr::Io(_) => SignInState::Unknown("spawn gate unavailable".into()),
    })
}

/// Sandbox settings for ACP probes, matching a default broker launch and
/// failing closed whenever sandboxing is requested (never falling back
/// unsandboxed unless the policy explicitly sets `sandbox off` or
/// `sandbox_mode` is `Some(false)`).
#[derive(Clone)]
pub struct ProbeSandbox {
    pub home: PathBuf,
    pub policy_name: Option<String>,
    pub sandbox_mode: Option<bool>,
    pub spawner: Option<SandboxSpawnFn>,
    pub setup_cmd: String,
}

/// Returns the exact command shown when host sandboxing is unavailable.
pub fn default_sandbox_setup_cmd() -> String {
    let bin = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok().or(Some(p)))
        .map(|p| p.display().to_string())
        .filter(|s| s.starts_with('/'))
        .unwrap_or_else(|| "backmux".to_string());
    format!("sudo {bin} sandbox setup")
}

/// Formats the user-facing sandbox-unavailable message for a given root flag.
pub fn sandbox_unavailable_hint_for(reason: &str, setup_cmd: &str, is_root: bool) -> String {
    if is_root || reason.to_ascii_lowercase().contains("as root") {
        "the sandbox does not run as root; start Backmux as your own user".to_string()
    } else {
        format!("sandbox unavailable — run {setup_cmd}")
    }
}

/// Formats the user-facing sandbox-unavailable message: running as root cannot
/// be fixed with `sandbox setup`, so direct the person to run as their user.
pub fn sandbox_unavailable_hint(reason: &str, setup_cmd: &str) -> String {
    sandbox_unavailable_hint_for(reason, setup_cmd, unsafe { libc::geteuid() } == 0)
}

fn resolve_true_binary() -> String {
    let path_var = std::env::var("PATH").unwrap_or_default();
    if let Some(p) = crate::acp::registry::find_on_path(&path_var, "true") {
        return p.to_string_lossy().into_owned();
    }
    for cand in ["/usr/bin/true", "/bin/true"] {
        if Path::new(cand).is_file() {
            return cand.to_string();
        }
    }
    "true".to_string()
}

/// Verifies that the configured probe sandbox can spawn a child under the
/// active policy (running `true` inside the sandbox when sandboxing is
/// enabled). Fails closed on `Unavailable`, `Fatal`, or a missing store.
pub fn check_probe_sandbox(cwd: &Path, sandbox: &ProbeSandbox) -> Result<(), SignInState> {
    let pol_name = sandbox.policy_name.as_deref().unwrap_or("default");
    let spec = load_policy(&sandbox.home, pol_name).map_err(SignInState::SandboxFailed)?;
    let want_sb = sandbox.sandbox_mode.unwrap_or(spec.sandbox == Some(true));
    if !want_sb {
        return Ok(());
    }
    let Some(spawner) = sandbox.spawner.as_ref() else {
        return Err(SignInState::Unknown(
            "store unavailable; sign-in check skipped".into(),
        ));
    };
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe_id = format!("probe-check-{}-{seq}", std::process::id());
    let safe_cwd = if cwd == Path::new("/") { std::env::temp_dir() } else { cwd.to_path_buf() };
    let cwd_str = safe_cwd.to_string_lossy();
    let argv = [resolve_true_binary()];
    match spawner(
        &probe_id,
        Some(cwd_str.as_ref()),
        Some(pol_name),
        None,
        &argv,
        &[],
    ) {
        Ok(child) => {
            let guard = ProbeGuard::sandboxed(child.pid, child.stderr, child.life_fd);
            drop(child.stdin);
            drop(child.stdout);
            drop(guard);
            Ok(())
        }
        Err(SandboxSpawnError::Unavailable(reason)) => Err(SignInState::SandboxUnavailable {
            reason,
            setup_cmd: sandbox.setup_cmd.clone(),
        }),
        Err(SandboxSpawnError::Fatal(reason)) => Err(SignInState::SandboxFailed(reason)),
    }
}

/// Default timeout for discovery or a single ACP sign-in check (override with `BACKMUX_ACP_PROBE_TIMEOUT_MS`).
pub const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const CLEAN_EXIT_WAIT: Duration = Duration::from_millis(200);
const ERR_AUTH_REQUIRED: i64 = -32000;
const ERR_METHOD_NOT_FOUND: i64 = -32601;

/// Auth method advertised in an ACP `initialize` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMethodInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Sign-in state determined strictly over ACP (never by reading credential files).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInState {
    SignedIn,
    /// The adapter opened a session but did not confirm authentication.
    SessionReady,
    NotChecked,
    NotRequired,
    SignedOut { auth_methods: Vec<AuthMethodInfo> },
    NeedsAdapter,
    SandboxUnavailable { reason: String, setup_cmd: String },
    SandboxFailed(String),
    TimedOut,
    Unknown(String),
}

/// Returns the configured ACP probe timeout (`BACKMUX_ACP_PROBE_TIMEOUT_MS`).
pub fn probe_timeout() -> Duration {
    std::env::var("BACKMUX_ACP_PROBE_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&ms| ms > 0 && ms <= 60_000)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_PROBE_TIMEOUT)
}

/// Unified check for whether an ACP JSON-RPC error indicates sign-in is required.
pub fn is_auth_required_rpc(code: Option<i64>, message: &str, data: Option<&Value>) -> bool {
    let msg = message.to_ascii_lowercase();
    if msg.starts_with("acp i/o error:") {
        return false;
    }
    if code == Some(ERR_AUTH_REQUIRED) {
        return true;
    }
    if let Some(d) = data {
        for ptr in ["/code", "/type", "/reason"] {
            if d.pointer(ptr)
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("auth_required"))
            {
                return true;
            }
        }
    }
    msg.contains("auth_required")
        || msg.contains("authentication required")
        || msg.contains("not authenticated")
        || msg.contains("not signed in")
        || msg.contains("login required")
        || msg.contains("unauthorized")
        || msg.contains("sign in")
}

pub(crate) fn is_auth_required_error(err: &Value) -> bool {
    let code = err.get("code").and_then(Value::as_i64);
    let msg = err.get("message").and_then(Value::as_str).unwrap_or("");
    is_auth_required_rpc(code, msg, err.get("data"))
}

/// Test-only helper probing one ACP adapter command unsandboxed via ACP.
#[cfg(test)]
pub fn probe_acp_command(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    timeout: Duration,
    cancel: &CancelPipe,
) -> SignInState {
    probe_acp_command_with_sandbox(argv, env, cwd, timeout, cancel, None)
}

/// Probes one ACP adapter command inside Backmux's native sandbox when
/// `sandbox` is provided (matching a default broker launch and failing closed
/// on any sandbox error; runs unsandboxed ONLY when the policy explicitly sets
/// `sandbox off` or `sandbox_mode` is `Some(false)`).
pub fn probe_acp_command_with_sandbox(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    timeout: Duration,
    cancel: &CancelPipe,
    sandbox: Option<&ProbeSandbox>,
) -> SignInState {
    run_probe(argv, env, cwd, timeout, cancel, sandbox, None)
}

/// Status-only probes stop before session/new, including when status is unknown.
fn run_probe(
    argv: &[String], env: &[(String, String)], cwd: &Path, timeout: Duration,
    cancel: &CancelPipe, sandbox: Option<&ProbeSandbox>, report: Option<&mut AccountReport>,
) -> SignInState {
    let deadline = Instant::now() + timeout;
    let mut probe = Probe { argv, env, cwd, deadline, cancel, sandbox, report, downgraded: false };
    let state = inspect(&mut probe, false);
    // A v1 agent may accept a v2 greeting while ignoring capabilities.auth.terminal.
    // Reconnect only when login is needed. Never repeat session/new.
    if probe.downgraded && !cancel.is_cancelled() && Instant::now() < deadline
        && matches!(&state, SignInState::SignedOut { auth_methods } if !auth_methods.iter().any(|m| m.kind == "terminal"))
    {
        if let SignInState::SignedOut { auth_methods } = inspect(&mut probe, true) {
            if !auth_methods.is_empty() {
                return SignInState::SignedOut { auth_methods };
            }
        }
    }
    state
}

struct Probe<'a> {
    argv: &'a [String],
    env: &'a [(String, String)],
    cwd: &'a Path,
    deadline: Instant,
    cancel: &'a CancelPipe,
    sandbox: Option<&'a ProbeSandbox>,
    report: Option<&'a mut AccountReport>,
    downgraded: bool,
}

fn inspect(probe: &mut Probe<'_>, login_only: bool) -> SignInState {
    let Probe { argv, env, cwd, deadline, cancel, sandbox, .. } = *probe;
    let report = &mut probe.report;
    if cancel.is_cancelled() {
        return SignInState::Unknown("cancelled".into());
    }
    if argv.is_empty() {
        return SignInState::Unknown("empty command".into());
    }
    let (_guard, mut stdin, stdout) =
        match spawn_probe_with_policy(argv, env, cwd, sandbox, deadline, cancel) {
            Ok(parts) => parts,
            Err(state) => return state,
        };
    if cancel.is_cancelled() {
        return SignInState::Unknown("cancelled".into());
    }
    if Instant::now() >= deadline {
        return SignInState::TimedOut;
    }
    let stdout_fd = stdout.as_raw_fd();
    set_nonblock(stdout_fd);

    let mut buf = Vec::new();
    let mut next_id = 1u64;

    let mut proto = if login_only { 1 } else { super::protocol::ACP_PROTOCOL_VERSION };
    let init_resp = {
        loop {
            let id = next_id;
            next_id += 1;
            let mut params = InitializeParams::new(proto, "backmux-probe", env!("CARGO_PKG_VERSION")).wire();
            if proto == 2 {
                params["capabilities"]["auth"] = json!({"terminal": {}});
            } else {
                params["clientCapabilities"]["auth"] = json!({"terminal": true});
            }
            let req = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "initialize",
                "params": params
            });
            if let Err(e) = write_rpc(&mut stdin, &req) {
                return SignInState::Unknown(e);
            }
            let resp = match read_response_for_id(stdout_fd, &mut buf, id, deadline, cancel) {
                Ok(v) => v,
                Err(ReadErr::Timeout) => return SignInState::TimedOut,
                Err(ReadErr::Cancelled) => return SignInState::Unknown("cancelled".into()),
                Err(ReadErr::Eof) => return SignInState::Unknown("closed before initialize".into()),
                Err(ReadErr::Io(e)) => return SignInState::Unknown(e),
            };
            if let Some(err) = resp.get("error") {
                if proto == 2 && retry_v1(err) {
                    proto = 1;
                    continue;
                }
                if is_auth_required_error(err) {
                    return SignInState::SignedOut { auth_methods: Vec::new() };
                }
                let msg = err.get("message").and_then(Value::as_str).unwrap_or("initialize failed");
                return SignInState::Unknown(msg.to_string());
            }
            break resp;
        }
    };

    let init_res = &init_resp["result"];
    let support = match super::lifecycle::Support::from_init(init_res) {
        Ok(support) => support,
        Err(message) => return SignInState::Unknown(message),
    };
    if support.version > proto {
        return SignInState::Unknown("The adapter selected a higher protocol version than requested.".into());
    }
    probe.downgraded = proto == 2 && support.version == 1;
    let auth_methods = parse_auth_methods(init_res);

    if let Some(r) = report.as_deref_mut() {
        r.supported = Some(supports_auth_status(init_res));
        r.logout = super::auth::logout_method(init_res, support.version);
        r.methods = auth_methods.iter().map(|m| m.name.clone()).collect();
    }
    if login_only {
        drop(stdin);
        wait_stdout_eof(stdout_fd, (Instant::now() + CLEAN_EXIT_WAIT).min(deadline), cancel);
        return SignInState::SignedOut { auth_methods };
    }
    if supports_auth_status(init_res) {
        let id = next_id;
        next_id += 1;
        let req = json!({"jsonrpc": "2.0", "id": id, "method": "auth/status", "params": {}});
        if let Err(e) = write_rpc(&mut stdin, &req) {
            return SignInState::Unknown(e);
        }
        match read_response_for_id(stdout_fd, &mut buf, id, deadline, cancel) {
            Ok(mut resp) => {
                if let Some(r) = report.as_deref_mut() {
                    // A slow adapter can finish its check with a connection-wide snapshot.
                    while resp["result"]["state"] == "unknown" {
                        match super::probe_io::read_message(stdout_fd, &mut buf, deadline, cancel, None) {
                            Ok(Some(msg)) if msg["method"] == "auth/status_update" && msg.get("id").is_none() => {
                                resp["result"] = msg["params"].clone();
                            }
                            Ok(_) => continue,
                            Err(_) => break,
                        }
                    }
                    r.read_accounts(&resp["result"]);
                }
                if let Some(err) = resp.get("error") {
                    let code = err.get("code").and_then(Value::as_i64).unwrap_or(0);
                    if is_auth_required_error(err) {
                        drop(stdin);
                        wait_stdout_eof(stdout_fd, Instant::now() + CLEAN_EXIT_WAIT, cancel);
                        return SignInState::SignedOut { auth_methods };
                    }
                    if code != ERR_METHOD_NOT_FOUND {
                        let msg = err.get("message").and_then(Value::as_str).unwrap_or("auth/status failed");
                        return SignInState::Unknown(msg.to_string());
                    }
                } else if let Some(state) = parse_auth_status_result(&resp["result"], &auth_methods) {
                    drop(stdin);
                    wait_stdout_eof(stdout_fd, Instant::now() + CLEAN_EXIT_WAIT, cancel);
                    return state;
                }
            }
            Err(ReadErr::Timeout) => return SignInState::TimedOut,
            Err(ReadErr::Cancelled) => return SignInState::Unknown("cancelled".into()),
            Err(ReadErr::Eof) => return SignInState::Unknown("closed during auth/status".into()),
            Err(ReadErr::Io(e)) => return SignInState::Unknown(e),
        }
    }

    if report.is_some() {
        drop(stdin);
        wait_stdout_eof(stdout_fd, Instant::now() + CLEAN_EXIT_WAIT, cancel);
        return SignInState::NotChecked;
    }
    let id = next_id;
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/new",
        "params": {"cwd": cwd.to_string_lossy(), "mcpServers": []}
    });
    if let Err(e) = write_rpc(&mut stdin, &req) {
        return SignInState::Unknown(e);
    }
    let outcome = match read_response_for_id(stdout_fd, &mut buf, id, deadline, cancel) {
        Ok(resp) => {
            if let Some(err) = resp.get("error") {
                if is_auth_required_error(err) {
                    SignInState::SignedOut { auth_methods }
                } else {
                    let msg = err.get("message").and_then(Value::as_str).unwrap_or("session/new failed");
                    SignInState::Unknown(msg.to_string())
                }
            } else {
                let Some(sid) = resp.pointer("/result/sessionId").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
                    return SignInState::Unknown("session/new returned no session ID".into());
                };
                if support.close {
                    let close_id = id + 1;
                    let close = json!({
                        "jsonrpc": "2.0",
                        "id": close_id,
                        "method": "session/close",
                        "params": {"sessionId": sid}
                    });
                    if write_rpc(&mut stdin, &close).is_ok() {
                        let _ = read_response_for_id(stdout_fd, &mut buf, close_id, deadline, cancel);
                    }
                }
                SignInState::SessionReady
            }
        }
        Err(ReadErr::Timeout) => SignInState::TimedOut,
        Err(ReadErr::Cancelled) => SignInState::Unknown("cancelled".into()),
        Err(ReadErr::Eof) => SignInState::Unknown("closed during session/new".into()),
        Err(ReadErr::Io(e)) => SignInState::Unknown(e),
    };
    drop(stdin);
    wait_stdout_eof(stdout_fd, (Instant::now() + CLEAN_EXIT_WAIT).min(deadline), cancel);
    outcome
}

pub(crate) fn spawn_probe_with_policy(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    sandbox: Option<&ProbeSandbox>,
    deadline: Instant,
    cancel: &CancelPipe,
) -> Result<(ProbeGuard, std::fs::File, std::fs::File), SignInState> {
    if let Some(sb) = sandbox {
        let pol_name = sb.policy_name.as_deref().unwrap_or("default");
        let spec = load_policy(&sb.home, pol_name).map_err(SignInState::SandboxFailed)?;
        let want_sb = sb.sandbox_mode.unwrap_or(spec.sandbox == Some(true));
        if want_sb {
            let Some(spawner) = sb.spawner.as_ref() else {
                return Err(SignInState::Unknown(
                    "store unavailable; sign-in check skipped".into(),
                ));
            };
            let _gate = acquire_spawn_gate(deadline, cancel)?;
            if cancel.is_cancelled() {
                return Err(SignInState::Unknown("cancelled".into()));
            }
            if Instant::now() >= deadline {
                return Err(SignInState::TimedOut);
            }
            let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
            let probe_id = format!("probe-{}-{seq}", std::process::id());
            let safe_cwd = if cwd == Path::new("/") { std::env::temp_dir() } else { cwd.to_path_buf() };
            let cwd_str = safe_cwd.to_string_lossy();
            return match spawner(
                &probe_id,
                Some(cwd_str.as_ref()),
                Some(pol_name),
                None,
                argv,
                env,
            ) {
                Ok(child) => {
                    let guard = ProbeGuard::sandboxed(child.pid, child.stderr, child.life_fd);
                    Ok((guard, child.stdin, child.stdout))
                }
                Err(SandboxSpawnError::Unavailable(reason)) => {
                    Err(SignInState::SandboxUnavailable {
                        reason,
                        setup_cmd: sb.setup_cmd.clone(),
                    })
                }
                Err(SandboxSpawnError::Fatal(reason)) => Err(SignInState::SandboxFailed(reason)),
            };
        }
    }
    spawn_isolated_probe(argv, env, cwd)
        .map_err(|e| SignInState::Unknown(format!("cannot start probe: {e}")))
}
