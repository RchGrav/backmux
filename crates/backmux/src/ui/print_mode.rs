//! Non-interactive print mode (`backmux interface -p/--print "query"` with
//! `--output-format text|json`).
//!
//! Runs headless without a TTY, starts a fresh broker (or continues/resumes
//! with `-c`/`-r`), applies optional `--model` and `--permission-mode`, sends
//! the query, prints the final answer to stdout, and cleanly ends any broker
//! it started (unless another client is attached).

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use super::agent_conn::Connection;
use super::agent_pane::client_name;
use super::agent_tasks::resolve_default_start;
use super::config_picker::PolicyChoice;
use super::print_session::drive_print_session;
use super::session_mgr::{
    find_session_target, list_folder_sessions, request_shutdown_if_sole, restart_ended_broker,
    SoleShutdown,
};
use super::setup::UiSettings;
use super::{InterfaceConfig, OutputFormat, UiError};
use crate::acp::probe::CancelPipe;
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
    let mut cwd = PathBuf::from(&cfg.cwd);
    let home = resolve_home_dir().map_err(UiError::Message)?;
    let mut settings = UiSettings::load(&home);
    if let Some(id) = cfg.resume_target.as_deref().filter(|id| id.contains(':')) {
        let cancel = crate::acp::probe::CancelPipe::new().map_err(|e| UiError::Message(e.to_string()))?;
        let (harness, prompt) =
            super::project_history::prepare(&store, &cwd, id, &cancel)
                .map_err(UiError::Message)?;
        settings.default_agent = Some(harness);
        cfg.resume_target = None;
        query = format!("{prompt}\nCurrent user request\n{query}");
    }
    let cname = client_name(settings.chat_name.as_deref());
    let desired_policy = cfg.skip_permissions.then_some(PolicyChoice::AllowAll);

    let (broker_id, started_by_us) = resolve_print_broker(
        &mut cfg,
        &store,
        &home,
        &mut cwd,
        &settings,
        cname.clone(),
        desired_policy,
    )?;
    cfg.cwd = cwd.to_string_lossy().into_owned();
    let guard = BrokerGuard {
        store: store.clone(),
        cwd: cwd.clone(),
        broker_id: broker_id.clone(),
        started_by_us,
    };

    let sock =
        broker_socket_path(&store, &broker_id).map_err(|e| UiError::Message(e.to_string()))?;
    let conn = Connection::open(sock, CONNECT_WAIT);

    let res = drive_print_session(&conn, &cfg, &cname, &query, &broker_id);
    guard.finish(Some(conn));
    let outcome = res?;

    let mut out = io::stdout();
    match cfg.output_format {
        OutputFormat::Text => {
            let text = if out.is_terminal() {
                super::format_ui::sanitize_agent_text(&outcome.text)
            } else {
                outcome.text
            };
            out.write_all(text.as_bytes())?;
            if !text.ends_with('\n') {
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
    cfg: &mut InterfaceConfig,
    store: &Path,
    home: &Path,
    cwd: &mut PathBuf,
    settings: &UiSettings,
    cname: String,
    desired_policy: Option<PolicyChoice>,
) -> Result<(String, bool), UiError> {
    if cfg.continue_recent {
        let sessions = list_folder_sessions(store, cwd);
        let latest = sessions.into_iter().next().ok_or_else(|| {
            UiError::Message("no earlier session found in this folder to continue".into())
        })?;
        if latest.running {
            return Err(UiError::Message(
                "Cannot use --print with a running session. Use backmux interface to attach or start a new session."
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
                "Cannot use --print with a running session. Use backmux interface to attach or start a new session."
                    .into(),
            ));
        }
        restart_ended_broker(&found.broker_id, cwd).map_err(UiError::Message)?;
        return Ok((found.broker_id, true));
    }
    if settings.agents_off {
        return Err(UiError::Message("agent features are off".into()));
    }
    let global = settings.default_agent.as_deref().and_then(|id| id.strip_prefix("profile:"));
    if let Some(profile_name) = cfg.profile.as_deref().or(global) {
        let profile = crate::bmux::profiles::find_profile(store, profile_name).ok_or_else(|| {
            UiError::Message(format!("no saved agent profile named '{profile_name}'"))
        })?;
        profile.validate().map_err(UiError::Message)?;
        if let Some(dir) = profile.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let p = Path::new(dir);
            if !p.is_dir() {
                return Err(UiError::Message(format!(
                    "saved working directory '{dir}' for profile '{profile_name}' does not exist"
                )));
            }
            *cwd = p.to_path_buf();
        }
        let auto_name;
        let effective_name = match cfg.session_name.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(explicit) => Some(explicit),
            None => {
                auto_name = crate::bmux::profiles::unique_profile_session_name(
                    store,
                    cwd,
                    &profile.name,
                );
                Some(auto_name.as_str())
            }
        };
        let policy = profile.policy.as_deref().or(settings.default_policy.as_deref());
        let cancel = CancelPipe::new_or_unarmed();
        return match profile.connection {
            crate::bmux::profiles::ConnectionMode::Direct => start_print_direct(
                store,
                home,
                cwd,
                &profile.harness,
                cname,
                desired_policy,
                effective_name,
                &cfg.add_dirs,
                policy,
                &cancel,
            ),
            crate::bmux::profiles::ConnectionMode::Proxy(route) => {
                let provider = &route.provider;
                let model = &route.model;
                if let Some(want_model) = cfg.model.as_deref() {
                    if !want_model.eq_ignore_ascii_case(model) {
                        return Err(UiError::Message(format!(
                            "cannot apply --model '{want_model}' to routed profile '{profile_name}' ({provider} · {model})"
                        )));
                    }
                    cfg.model = None;
                }
                if let Ok(ep) = crate::bmux::providers::Endpoint::get(store, provider) {
                    if let Some(cred_name) = route.credential_for(&ep).filter(|_| !route.offline) {
                        let has_key = crate::bmux::providers::credentials(store)
                            .map(|keys| keys.iter().any(|(k, _)| k == cred_name))
                            .unwrap_or(false);
                        if !has_key {
                            return Err(UiError::Message(format!(
                                "vault credential '{cred_name}' is not set for provider '{provider}'; run 'backmux vault create {cred_name}' first"
                            )));
                        }
                    }
                }
                let launch_pol =
                    super::agent_cmd::resolve_launch_policy(policy);
                let (receipt, alias_note) =
                    crate::acp::launch::start_broker(crate::acp::launch::OperatorBroker {
                        store,
                        cwd,
                        harness: &profile.harness,
                        command: &route.command(),
                        credential: None,
                        policy: launch_pol.as_deref(),
                        session_name: effective_name,
                        add_dirs: &cfg.add_dirs,
                    })
                    .map_err(UiError::Message)?;
                let broker_id = receipt.broker.id().to_owned();
                if let Some(sn) = effective_name {
                    let _ = super::session_mgr::save_session_name(store, &broker_id, sn);
                }
                if let Some(note) = alias_note {
                    eprintln!("backmux: {note}");
                }
                Ok((broker_id, true))
            }
        };
    }
    let default_id = settings.default_agent.as_deref().ok_or_else(|| {
        UiError::Message(
            "no default agent is set; run 'backmux config set default-agent <id>' first".into(),
        )
    })?;
    let cancel = CancelPipe::new_or_unarmed();
    start_print_direct(
        store,
        home,
        cwd,
        default_id,
        cname,
        desired_policy,
        cfg.session_name.as_deref(),
        &cfg.add_dirs,
        settings.default_policy.as_deref(),
        &cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn start_print_direct(
    store: &Path,
    home: &Path,
    cwd: &Path,
    agent_id: &str,
    cname: String,
    desired_policy: Option<PolicyChoice>,
    session_name: Option<&str>,
    add_dirs: &[String],
    launch_policy: Option<&str>,
    cancel: &CancelPipe,
) -> Result<(String, bool), UiError> {
    let (target, started, alias_note) = match resolve_default_start(
        store,
        home,
        cwd,
        agent_id,
        cname,
        desired_policy,
        session_name,
        add_dirs,
        launch_policy,
        cancel,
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
                "agent '{agent_id}' needs its ACP adapter installed; run 'backmux interface' to install it"
            )));
        }
    };
    if let Some(note) = alias_note {
        eprintln!("backmux: {note}");
    }
    Ok((target.broker_id, started))
}
