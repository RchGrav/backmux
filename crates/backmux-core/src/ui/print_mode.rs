//! Non-interactive print mode (`backmux interface -p/--print "query"` with
//! `--output-format text|json`).
//!
//! Runs headless without a TTY, starts a fresh broker (or continues/resumes
//! with `-c`/`-r`), applies optional `--model` and `--permission-mode`, sends
//! the query, prints the final answer to stdout, and cleanly ends any broker
//! it started (unless another client is attached).

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde_json::{json, Value};

use super::agent_conn::{ConnEvent, Connection};
use super::agent_pane::client_name;
use super::agent_tasks::resolve_default_start;
use super::config_picker::PolicyChoice;
use super::session_config::ConfigOptions;
use super::session_mgr::{
    find_session_target, list_folder_sessions, request_shutdown_if_sole, restart_ended_broker,
    SoleShutdown,
};
use super::setup::UiSettings;
use super::wakeup::Wakeup;
use super::{InterfaceConfig, OutputFormat, UiError};
use crate::acp::registry::resolve_home_dir;
use crate::acp::sock::broker_socket_path;

const CONNECT_WAIT: Duration = Duration::from_secs(15);

struct BrokerGuard {
    store: PathBuf,
    cwd: PathBuf,
    broker_id: String,
    started_by_us: bool,
}

impl BrokerGuard {
    fn finish(self, conn: Option<Connection>) {
        if !self.started_by_us {
            drop(conn);
            return;
        }
        let res = request_shutdown_if_sole(&self.store, &self.broker_id, conn, &self.cwd);
        match res {
            SoleShutdown::ShutDown => {}
            SoleShutdown::KeptForOthers(_) => eprintln!(
                "backmux: broker {} kept running for another attached client",
                self.broker_id
            ),
            SoleShutdown::Failed(why) => eprintln!(
                "backmux: warning: broker {} kept running ({why})",
                self.broker_id
            ),
        }
    }
}

/// Runs `backmux interface -p/--print` non-interactively.
pub fn run_print_mode(mut cfg: InterfaceConfig) -> Result<(), UiError> {
    #[cfg(not(target_os = "linux"))]
    super::agent_cmd::capture_startup_self_bin();
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
    let mut query = cfg
        .initial_query
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| UiError::Message("-p/--print requires a query".into()))?
        .to_string();
    let store = cfg
        .store_dir
        .clone()
        .ok_or_else(|| UiError::Message("cannot find Backmux store".into()))?;
    let cwd = PathBuf::from(&cfg.cwd);
    let home = resolve_home_dir().map_err(UiError::Message)?;
    let mut settings = UiSettings::load(&home);
    if let Some(id) = cfg.resume_target.as_deref().filter(|id|id.contains(':')) {
        let (harness,prompt) = super::project_history::prepare(&store, &cwd, id, &AtomicBool::new(false))
            .map_err(UiError::Message)?;
        settings.default_agent = Some(harness);
        cfg.resume_target = None;
        query = format!("{prompt}\nCurrent user request\n{query}");
    }
    let cname = client_name(settings.chat_name.as_deref());
    let desired_policy = cfg.skip_permissions.then_some(PolicyChoice::AllowAll);

    let (broker_id, started_by_us) = resolve_print_broker(
        &cfg,
        &store,
        &home,
        &cwd,
        &settings,
        cname.clone(),
        desired_policy,
    )?;
    let guard = BrokerGuard {
        store: store.clone(),
        cwd: cwd.clone(),
        broker_id: broker_id.clone(),
        started_by_us,
    };

    let sock = broker_socket_path(&store, &broker_id).map_err(|e| UiError::Message(e.to_string()))?;
    let wakeup = Wakeup::without_input()?;
    let conn = Connection::open_with_wake(sock, CONNECT_WAIT, Some(wakeup.sender()));

    let res = drive_print_session(
        &conn,
        &wakeup,
        &cfg,
        &cname,
        &query,
        &broker_id,
    );
    guard.finish(Some(conn));
    let outcome = res?;

    let mut out = io::stdout();
    match cfg.output_format {
        OutputFormat::Text => {
            out.write_all(outcome.text.as_bytes())?;
            if !outcome.text.ends_with('\n') {
                out.write_all(b"\n")?;
            }
        }
        OutputFormat::Json => {
            let payload = json!({
                "session_id": outcome.session_id,
                "broker_id": outcome.broker_id,
                "result": outcome.text,
                "stop_reason": outcome.stop_reason,
            });
            writeln!(out, "{payload}")?;
        }
    }
    out.flush()?;
    Ok(())
}

fn resolve_print_broker(
    cfg: &InterfaceConfig,
    store: &Path,
    home: &Path,
    cwd: &Path,
    settings: &UiSettings,
    cname: String,
    desired_policy: Option<PolicyChoice>,
) -> Result<(String, bool), UiError> {
    if cfg.continue_recent {
        let sessions = list_folder_sessions(store, cwd);
        let latest = sessions
            .into_iter()
            .next()
            .ok_or_else(|| UiError::Message("no earlier session found in this folder to continue".into()))?;
        if latest.running {
            return Err(UiError::Message(
                "cannot run --print against a running session; stop or detach it first, or start a new session"
                    .into(),
            ));
        }
        restart_ended_broker(&latest.broker_id, cwd).map_err(UiError::Message)?;
        return Ok((latest.broker_id, true));
    }
    if let Some(target) = cfg.resume_target.as_deref() {
        let found = find_session_target(store, cwd, target).map_err(UiError::Message)?;
        if found.running {
            return Err(UiError::Message(
                "cannot run --print against a running session; stop or detach it first, or start a new session"
                    .into(),
            ));
        }
        restart_ended_broker(&found.broker_id, cwd).map_err(UiError::Message)?;
        return Ok((found.broker_id, true));
    }
    if settings.agents_off {
        return Err(UiError::Message("agent features are off".into()));
    }
    let default_id = settings.default_agent.as_deref().ok_or_else(|| {
        UiError::Message("no default agent is set; run 'backmux config set default-agent <id>' first".into())
    })?;
    let cancel = AtomicBool::new(false);
    let (target, started, alias_note) = match resolve_default_start(
        store,
        home,
        cwd,
        default_id,
        cname,
        desired_policy,
        cfg.session_name.as_deref(),
        &cfg.add_dirs,
        None,
        &cancel,
    )
    .map_err(UiError::Message)?
    {
        super::agent_tasks::StartOutcome::Started {
            target,
            started,
            alias_note,
            ..
        } => (target, started, alias_note),
        super::agent_tasks::StartOutcome::NeedsInstall(_) => {
            return Err(UiError::Message(format!(
                "default agent '{default_id}' needs its ACP adapter installed; run 'backmux interface' to install it"
            )));
        }
    };
    if let Some(note) = alias_note {
        eprintln!("backmux: {note}");
    }
    Ok((target.broker_id, started))
}

struct PrintOutcome {
    session_id: String,
    broker_id: String,
    text: String,
    stop_reason: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Init,
    Join,
    ApplyOpts,
    Prompt,
}

fn drive_print_session(
    conn: &Connection,
    wakeup: &Wakeup,
    cfg: &InterfaceConfig,
    cname: &str,
    query: &str,
    broker_id: &str,
) -> Result<PrintOutcome, UiError> {
    let mut next_id: u64 = 1;
    let mut alloc = || {
        let id = next_id;
        next_id += 1;
        id
    };
    let mut stage = Stage::Init;
    let mut pending_id: u64 = 0;
    let mut session_id = String::new();
    let mut opt_queue: Vec<(String, Value)> = Vec::new();
    let mut text = String::new();
    let mut replaying = true;
    let mut permission_refused = false;

    loop {
        let events = conn.poll();
        if events.is_empty() {
            let _ = wakeup.wait(-1)?;
            continue;
        }
        for ev in events {
            match ev {
                ConnEvent::Connected => {
                    pending_id = alloc();
                    let req = json!({
                        "jsonrpc": "2.0",
                        "id": pending_id,
                        "method": "initialize",
                        "params": {
                            "protocolVersion": 1,
                            "clientCapabilities": {"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false},
                            "clientInfo": {"name": "backmux-interface", "version": env!("CARGO_PKG_VERSION")},
                            "_meta": {"backmux": {"role": "controller", "owner": true, "client": {"name": cname}}},
                        }
                    });
                    conn.send(req.to_string());
                }
                ConnEvent::Closed(why) => {
                    return Err(UiError::Message(format!("broker connection closed: {why}")));
                }
                ConnEvent::Line(line) => {
                    let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else {
                        continue;
                    };
                    if let Some(method) = msg.get("method").and_then(Value::as_str) {
                        if method == "_backmux/event" {
                            let ev_type = msg.pointer("/params/event/type").and_then(Value::as_str);
                            if ev_type == Some("replay_complete") {
                                replaying = false;
                            } else if ev_type == Some("startup_failed") {
                                let detail = msg
                                    .pointer("/params/event/message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("agent failed to start");
                                return Err(UiError::Message(detail.to_string()));
                            }
                        } else if method == "session/update" {
                            let is_replay = msg
                                .pointer("/params/_meta/backmux/replayed")
                                .and_then(Value::as_bool)
                                .unwrap_or(false);
                            if !replaying && !is_replay && stage == Stage::Prompt {
                                let update = &msg["params"]["update"];
                                if update.get("sessionUpdate").and_then(Value::as_str)
                                    == Some("agent_message_chunk")
                                {
                                    if let Some(t) =
                                        update.pointer("/content/text").and_then(Value::as_str)
                                    {
                                        text.push_str(t);
                                    }
                                }
                            }
                        } else if method == "session/request_permission" {
                            if let Some(req_id) = msg.get("id") {
                                let opt_id = if cfg.skip_permissions {
                                    pick_allow_option(&msg["params"])
                                } else {
                                    None
                                };
                                let outcome = match opt_id {
                                    Some(id) => json!({"outcome": "selected", "optionId": id}),
                                    None => {
                                        permission_refused = true;
                                        let desc = describe_permission(&msg["params"]);
                                        eprintln!(
                                            "backmux: permission request refused in --print mode ({desc}); pass --dangerously-skip-permissions to allow"
                                        );
                                        json!({"outcome": "cancelled"})
                                    }
                                };
                                let resp = json!({
                                    "jsonrpc": "2.0",
                                    "id": req_id,
                                    "result": {"outcome": outcome},
                                });
                                conn.send(resp.to_string());
                            }
                        } else if let Some(req_id) = msg.get("id") {
                            let resp = json!({
                                "jsonrpc": "2.0",
                                "id": req_id,
                                "error": {"code": -32601, "message": "method not found"},
                            });
                            conn.send(resp.to_string());
                        }
                        continue;
                    }
                    let Some(resp_id) = msg.get("id").and_then(Value::as_u64) else {
                        continue;
                    };
                    if resp_id != pending_id {
                        continue;
                    }
                    if let Some(err) = msg.get("error") {
                        let emsg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("agent request failed");
                        return Err(UiError::Message(emsg.to_string()));
                    }
                    let result = &msg["result"];
                    match stage {
                        Stage::Init => {
                            let protocol = result["protocolVersion"].as_u64().unwrap_or(1);
                            session_id = result
                                .pointer("/_meta/backmux/sessionId")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            let join_method =
                                if protocol >= 2 { "session/resume" } else { "session/load" };
                            pending_id = alloc();
                            let req = json!({
                                "jsonrpc": "2.0",
                                "id": pending_id,
                                "method": join_method,
                                "params": {
                                    "sessionId": session_id,
                                    "cwd": cfg.cwd,
                                    "mcpServers": [],
                                    "_meta": {"backmux": {"role": "controller", "owner": true, "client": {"name": cname}}},
                                }
                            });
                            conn.send(req.to_string());
                            stage = Stage::Join;
                        }
                        Stage::Join => {
                            replaying = false;
                            let mut config = ConfigOptions::default();
                            config.replace_from_result(result);
                            if cfg.skip_permissions {
                                opt_queue.push((
                                    "_backmux/set_policy".to_string(),
                                    json!({"mode": "allow_all"}),
                                ));
                            }
                            if let Some(model) = cfg.model.as_deref() {
                                opt_queue.push(resolve_option_call(&config, "model", "model", model, &session_id)?);
                            }
                            if let Some(mode) = cfg.permission_mode.as_deref() {
                                opt_queue.push(resolve_option_call(&config, "mode", "permission mode", mode, &session_id)?);
                            }
                            if let Some((m, p)) = opt_queue.first().cloned() {
                                opt_queue.remove(0);
                                pending_id = alloc();
                                conn.send(
                                    json!({"jsonrpc": "2.0", "id": pending_id, "method": m, "params": p})
                                        .to_string(),
                                );
                                stage = Stage::ApplyOpts;
                            } else {
                                pending_id = alloc();
                                conn.send(prompt_req(pending_id, &session_id, query).to_string());
                                stage = Stage::Prompt;
                            }
                        }
                        Stage::ApplyOpts => {
                            if let Some((m, p)) = opt_queue.first().cloned() {
                                opt_queue.remove(0);
                                pending_id = alloc();
                                conn.send(
                                    json!({"jsonrpc": "2.0", "id": pending_id, "method": m, "params": p})
                                        .to_string(),
                                );
                            } else {
                                pending_id = alloc();
                                conn.send(prompt_req(pending_id, &session_id, query).to_string());
                                stage = Stage::Prompt;
                            }
                        }
                        Stage::Prompt => {
                            let stop_reason = result
                                .get("stopReason")
                                .and_then(Value::as_str)
                                .unwrap_or("end_turn")
                                .to_string();
                            if permission_refused {
                                return Err(UiError::Message(
                                    "turn aborted: permission request was refused in --print mode"
                                        .into(),
                                ));
                            }
                            if matches!(stop_reason.as_str(), "cancelled" | "refusal" | "refused" | "error") {
                                return Err(UiError::Message(format!(
                                    "prompt did not complete normally (stop_reason: {stop_reason})"
                                )));
                            }
                            return Ok(PrintOutcome {
                                session_id,
                                broker_id: broker_id.to_string(),
                                text,
                                stop_reason,
                            });
                        }
                    }
                }
            }
        }
    }
}

fn prompt_req(id: u64, session_id: &str, query: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/prompt",
        "params": {
            "sessionId": session_id,
            "prompt": [{"type": "text", "text": query}],
        }
    })
}

fn resolve_option_call(
    config: &ConfigOptions,
    category: &str,
    label: &str,
    want: &str,
    session_id: &str,
) -> Result<(String, Value), UiError> {
    if config.find(category).is_none() {
        return Err(UiError::Message(format!(
            "this agent does not offer {label} selection"
        )));
    }
    let Some((opt, val)) = config.match_value(category, want) else {
        return Err(UiError::Message(format!("unknown {label} '{want}'")));
    };
    if opt.is_legacy_mode {
        Ok((
            "session/set_mode".to_string(),
            json!({"sessionId": session_id, "modeId": val.value}),
        ))
    } else if config.is_legacy_model(&opt.id) {
        Ok((
            "session/set_model".to_string(),
            json!({"sessionId": session_id, "modelId": val.value}),
        ))
    } else {
        Ok((
            "session/set_config_option".to_string(),
            json!({"sessionId": session_id, "configId": opt.id, "value": val.value}),
        ))
    }
}

fn describe_permission(params: &Value) -> String {
    let tc = &params["toolCall"];
    let title = tc.get("title").and_then(Value::as_str).unwrap_or("");
    let kind = tc.get("kind").and_then(Value::as_str).unwrap_or("");
    match (kind.is_empty(), title.is_empty()) {
        (false, false) => format!("{kind}: {title}"),
        (true, false) => title.to_string(),
        (false, true) => kind.to_string(),
        (true, true) => "tool call".to_string(),
    }
}

fn pick_allow_option(params: &Value) -> Option<String> {
    let opts = params.get("options")?.as_array()?;
    let id_of = |o: &Value| o.get("optionId").and_then(Value::as_str).map(str::to_string);
    for wanted in ["allow_once", "allow", "allow_always"] {
        if let Some(id) = opts
            .iter()
            .find(|o| o.get("kind").and_then(Value::as_str) == Some(wanted))
            .and_then(id_of)
        {
            return Some(id);
        }
    }
    opts.iter()
        .find(|o| {
            let kind = o
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let oid = o
                .get("optionId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let not_reject = !kind.starts_with("reject")
                && !kind.starts_with("deny")
                && !oid.starts_with("reject")
                && !oid.starts_with("deny");
            not_reject
                && (kind.contains("allow")
                    || kind.contains("approve")
                    || oid.contains("allow")
                    || oid.contains("approve"))
        })
        .and_then(id_of)
}
