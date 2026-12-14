//! Non-interactive print mode (`backmux interface -p/--print "query"` with
//! `--output-format text|json`).
//!
//! Runs headless without a TTY, starts a fresh broker (or continues/resumes
//! with `-c`/`-r`), applies optional `--model` and `--permission-mode`, sends
//! the query, prints the final answer to stdout, and cleanly ends any broker
//! it started (unless another client is attached).

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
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
    let default_id = settings.default_agent.as_deref().ok_or_else(|| {
        UiError::Message(
            "no default agent is set; run 'backmux config set default-agent <id>' first".into(),
        )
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
