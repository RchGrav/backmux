//! Event-driven ACP sign-in probing.
//!
//! Probes local ACP adapters strictly through ACP (`initialize`, `auth/status`,
//! or `session/new` followed by `session/close` per `docs/acp-interface.md`
//! §7.2) and never reads harness credential files.

use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

mod accounts;
pub use accounts::{agent_accounts, Account, AccountReport, AccountState};
use super::auth::{parse_auth_methods, parse_auth_status_result, supports_auth_status};
use crate::acp::probe_io::{
    read_response_for_id, set_nonblock, wait_stdout_eof, write_rpc, ReadErr, SpawnGate,
};
use crate::acp::probe_proc::{spawn_isolated_probe, ProbeGuard};
use crate::acp::protocol::{retry_v1, InitializeParams};

pub use crate::acp::discover::{discover_and_probe, DiscoveredHarness, DiscoveryReport};
#[cfg(test)]
pub use crate::acp::discover::discover_and_probe_with;
pub use crate::acp::probe_io::CancelPipe;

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
        || msg.contains("login expired")
        || msg.contains("login has expired")
        || msg.contains("run /login")
        || msg.contains("claude auth login")
        || msg.contains("token has expired")
        || msg.contains("unauthorized")
        || msg.contains("sign in")
}

pub(crate) fn is_auth_required_error(err: &Value) -> bool {
    let code = err.get("code").and_then(Value::as_i64);
    let msg = err.get("message").and_then(Value::as_str).unwrap_or("");
    is_auth_required_rpc(code, msg, err.get("data"))
}

/// Probes one ACP adapter command via ACP.
pub fn probe_acp_command(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    timeout: Duration,
    cancel: &CancelPipe,
) -> SignInState {
    run_probe(argv, env, cwd, timeout, cancel, None)
}

/// Status-only probes stop before session/new, including when status is unknown.
fn run_probe(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    timeout: Duration,
    cancel: &CancelPipe,
    report: Option<&mut AccountReport>,
) -> SignInState {
    let deadline = Instant::now() + timeout;
    let mut probe = Probe {
        argv,
        env,
        cwd,
        deadline,
        cancel,
        report,
        downgraded: false,
    };
    let state = inspect(&mut probe, false);
    // A v1 agent may accept a v2 greeting while ignoring capabilities.auth.terminal.
    // Reconnect only when login is needed. Never repeat session/new.
    if probe.downgraded
        && !cancel.is_cancelled()
        && Instant::now() < deadline
        && match &state {
            SignInState::SignedOut { auth_methods } => !auth_methods.iter().any(|m| m.kind == "terminal"),
            SignInState::NotChecked => probe.report.as_ref().is_some_and(|r| r.choices.is_empty()),
            _ => false,
        }
    {
        if let SignInState::SignedOut { auth_methods } = inspect(&mut probe, true) {
            if !auth_methods.is_empty() && matches!(state, SignInState::SignedOut { .. }) {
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
    report: Option<&'a mut AccountReport>,
    downgraded: bool,
}

fn inspect(probe: &mut Probe<'_>, login_only: bool) -> SignInState {
    let Probe {
        argv,
        env,
        cwd,
        deadline,
        cancel,
        ..
    } = *probe;
    let report = &mut probe.report;
    if cancel.is_cancelled() {
        return SignInState::Unknown("cancelled".into());
    }
    if argv.is_empty() {
        return SignInState::Unknown("empty command".into());
    }
    let (_guard, mut stdin, stdout) = match spawn_probe_guarded(argv, env, cwd, deadline, cancel, report.is_some()) {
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

    let mut proto = if login_only {
        1
    } else {
        super::protocol::ACP_PROTOCOL_VERSION
    };
    let init_resp = {
        loop {
            let id = next_id;
            next_id += 1;
            let mut params =
                InitializeParams::new(proto, "backmux-probe", env!("CARGO_PKG_VERSION")).wire();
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
                Err(ReadErr::Eof) => {
                    return SignInState::Unknown("closed before initialize".into())
                }
                Err(ReadErr::Io(e)) => return SignInState::Unknown(e),
            };
            if let Some(err) = resp.get("error") {
                if proto == 2 && retry_v1(err) {
                    proto = 1;
                    continue;
                }
                if is_auth_required_error(err) {
                    return SignInState::SignedOut {
                        auth_methods: Vec::new(),
                    };
                }
                let msg = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("initialize failed");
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
        return SignInState::Unknown(
            "The adapter selected a higher protocol version than requested.".into(),
        );
    }
    probe.downgraded = proto == 2 && support.version == 1;
    let auth_methods = parse_auth_methods(init_res);

    if let Some(r) = report.as_deref_mut() {
        r.supported = Some(supports_auth_status(init_res));
        r.logout = super::auth::logout_method(init_res, support.version);
        r.methods = auth_methods.iter().map(|m| m.name.clone()).collect();
        r.choices.clone_from(&auth_methods);
        if !login_only && super::provider_setup::advertised(init_res) {
            r.discovered = true;
            let id = next_id;
            next_id += 1;
            let req = json!({"jsonrpc":"2.0","id":id,"method":"providers/list","params":{}});
            if write_rpc(&mut stdin, &req).is_ok() {
                if let Ok(resp) = read_response_for_id(stdout_fd, &mut buf, id, deadline, cancel) {
                    if resp.get("error").is_none() {
                        r.bindings = super::provider_setup::discover(&resp["result"]);
                    }
                }
            }
        }
    }
    if login_only {
        drop(stdin);
        wait_stdout_eof(
            stdout_fd,
            (Instant::now() + CLEAN_EXIT_WAIT).min(deadline),
            cancel,
        );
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
                    while resp["result"]["state"] == "unknown" {
                        match super::probe_io::read_message(
                            stdout_fd, &mut buf, deadline, cancel, None,
                        ) {
                            Ok(Some(msg))
                                if msg["method"] == "auth/status_update"
                                    && msg.get("id").is_none() =>
                            {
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
                        let msg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("auth/status failed");
                        return SignInState::Unknown(msg.to_string());
                    }
                } else if let Some(state) = parse_auth_status_result(&resp["result"], &auth_methods)
                {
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
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("session/new failed");
                    SignInState::Unknown(msg.to_string())
                }
            } else {
                let Some(sid) = resp
                    .pointer("/result/sessionId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                else {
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
    wait_stdout_eof(
        stdout_fd,
        (Instant::now() + CLEAN_EXIT_WAIT).min(deadline),
        cancel,
    );
    outcome
}

pub(crate) fn spawn_probe_guarded(
    argv: &[String],
    env: &[(String, String)],
    cwd: &Path,
    deadline: Instant,
    cancel: &CancelPipe,
    provider: bool,
) -> Result<(ProbeGuard, std::fs::File, std::fs::File), SignInState> {
    let _gate = acquire_spawn_gate(deadline, cancel)?;
    if cancel.is_cancelled() {
        return Err(SignInState::Unknown("cancelled".into()));
    }
    if Instant::now() >= deadline {
        return Err(SignInState::TimedOut);
    }
    spawn_isolated_probe(argv, env, cwd, provider)
        .map_err(|e| SignInState::Unknown(format!("cannot start probe: {e}")))
}
