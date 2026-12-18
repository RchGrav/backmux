//! Session lifecycle methods for `AgentPane`: `-c` continue, `-r`/`/resume`
//! picker and direct resume, `/rename`, terminal title updates, initial
//! `--model`/`--permission-mode` application, and `/exit` broker ownership cleanup.

use std::io::{self, Write};
use std::ops::{Deref, DerefMut};

use crossterm::event::KeyEvent;

use super::agent_pane::{client_name, AgentPane};
use super::agent_tasks::PendingTask;
use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::resume_picker::{ResumePicker, ResumePickerOutcome};
use super::session::{Effect, SessionTarget};
use super::session_mgr::{
    find_session_target, list_folder_sessions, rename_session, request_shutdown_if_sole,
    restart_ended_broker, write_terminal_title, FolderSession, SoleShutdown,
};
use super::setup::UiSettings;
use crate::acp::harnesses::find_harness;
use crate::acp::registry::resolve_home_dir;

impl AgentPane {
    /// Starts a fresh broker for `default_agent` in the background.
    /// Pressing Esc cancels startup and leaves the interface idle.
    pub fn auto_start_default(&mut self, default_agent: &str) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            self.source_prompt = None;
            self.pending_first_run_save = None;
            return Vec::new();
        };
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        self.pending = Some(PendingTask::spawn_start(
            store,
            home,
            self.cwd.clone(),
            default_agent.to_string(),
            cname,
            self.skip_permissions.then_some(PolicyChoice::AllowAll),
            self.launch_name.clone(),
            self.add_dirs.clone(),
            self.launch_policy.clone(),
            self.wake.clone(),
        ));
        let display = find_harness(default_agent).map_or(default_agent, |s| s.display_name);
        vec![TranscriptEntry::Notice(format!(
            "Starting {display}… (Esc to cancel)"
        ))]
    }

    /// Starts `default_agent` when idle and queues `text` to be sent as soon as
    /// this pane joins as controller. Never queues behind an unrelated
    /// background task, and never steals control from another pane.
    pub fn prompt_with_default(&mut self, default_agent: &str, text: &str) -> Vec<TranscriptEntry> {
        if let Some(task) = &self.pending {
            if !task.is_starting_agent(default_agent) {
                self.restored_input = Some(text.to_string());
                return vec![
                    TranscriptEntry::Notice(
                        "Finish or cancel the current /agent action before sending a prompt."
                            .into(),
                    ),
                    TranscriptEntry::Plain(String::new()),
                ];
            }
            self.deferred_prompts.push_back(text.to_string());
            return vec![
                TranscriptEntry::UserMessage(text.to_string()),
                TranscriptEntry::Notice("Queued until the default agent is ready.".into()),
                TranscriptEntry::Plain(String::new()),
            ];
        }
        if let Some(name) = default_agent.strip_prefix("profile:") {
            self.initial_query = Some(text.to_string());
            return self.start_profile(name);
        }
        self.deferred_prompts.push_back(text.to_string());
        let mut out = vec![TranscriptEntry::UserMessage(text.to_string())];
        out.extend(self.start_or_ask_access(default_agent));
        out.push(TranscriptEntry::Plain(String::new()));
        out
    }

    pub(super) fn clear_deferred_prompts(&mut self, reason: &str) -> Option<TranscriptEntry> {
        self.source_prompt = None;
        if self.deferred_prompts.is_empty() {
            return None;
        }
        let joined = self.deferred_prompts.drain(..).collect::<Vec<_>>().join("\n");
        self.restored_input = Some(joined);
        Some(TranscriptEntry::Notice(reason.to_string()))
    }

    /// Applies CLI launch options (`-n`, `--model`, `--permission-mode`,
    /// `--add-dir`, and optional initial query). When `resuming` is true
    /// (`-c`/`-r`), `-n` is ignored so an existing session's title is not overwritten.
    pub fn configure_launch(
        &mut self,
        session_name: Option<String>,
        model: Option<String>,
        permission_mode: Option<String>,
        add_dirs: Vec<String>,
        initial_query: Option<String>,
        resuming: bool,
    ) {
        self.launch_name = if resuming {
            None
        } else {
            session_name.filter(|s| !s.trim().is_empty())
        };
        self.launch_model = model.filter(|s| !s.trim().is_empty());
        self.launch_permission_mode = permission_mode.filter(|s| !s.trim().is_empty());
        self.add_dirs = add_dirs;
        if let Some(q) = initial_query.filter(|s| !s.trim().is_empty()) {
            self.initial_query = Some(q);
        }
        if let Some(name) = self.launch_name.as_deref() {
            write_terminal_title(name);
        }
    }

    pub fn resume_picker(&self) -> Option<&ResumePicker> {
        self.resume_picker.as_ref()
    }

    /// Handles a key while the `/resume` picker is open.
    pub fn resume_picker_key(&mut self, key: KeyEvent) -> Vec<TranscriptEntry> {
        let store = self.store.clone();
        let Some(mut picker) = self.resume_picker.take() else {
            return Vec::new();
        };
        match picker.handle_key(key, store.as_deref()) {
            ResumePickerOutcome::Stay => {
                self.resume_picker = Some(picker);
                Vec::new()
            }
            ResumePickerOutcome::Cancel => Vec::new(),
            ResumePickerOutcome::Read { session, query } => self.read_history(session, query),
            ResumePickerOutcome::Resume(session) => self.resume_folder_session(session),
        }
    }

    /// Opens the `/resume` picker for the current folder.
    pub fn open_resume_picker(&mut self) -> Vec<TranscriptEntry> {
        self.history_task(None, None, None)
    }

    /// `-c` / `--continue`: resumes the most recent session in the current folder.
    pub fn continue_recent(&mut self) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.as_deref() else {
            return vec![TranscriptEntry::Notice(
                "The Backmux store cannot be found, so no session can be continued.".into(),
            )];
        };
        let sessions = list_folder_sessions(store, &self.cwd);
        let Some(latest) = sessions.into_iter().next() else {
            return vec![TranscriptEntry::Notice(
                "No earlier session found in this folder to continue. Use /agent list to start one.".into(),
            )];
        };
        self.resume_folder_session(latest)
    }

    /// `/resume [name|id]` (and alias `/continue [name|id]`).
    pub fn resume_command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        if args.is_empty() {
            return self.open_resume_picker();
        }
        if args.first().is_some_and(|s| s == "--agent") {
            if args.len() != 3 || !args[2].contains(':') {
                return vec![TranscriptEntry::Notice("Use /resume --agent <harness> <source:id>.".into())];
            }
            return self.history_task(None, Some(args[2].clone()), Some(args[1].clone()));
        }
        let target = args.join(" ");
        self.resume_by_target(&target)
    }

    /// `-r <name|id>` or `/resume <name|id>`.
    pub fn resume_by_target(&mut self, target: &str) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.as_deref() else {
            return vec![TranscriptEntry::Notice(
                "The Backmux store cannot be found, so no session can be resumed.".into(),
            )];
        };
        if target.contains(':') {
            return self.history_task(None, Some(target.into()), None);
        }
        match find_session_target(store, &self.cwd, target) {
            Ok(session) => self.resume_folder_session(session),
            Err(msg) => vec![TranscriptEntry::Notice(msg)],
        }
    }

    /// Resumes `session`: attaches to a running broker (never claiming ownership
    /// of someone else's broker), or restarts an ended broker via `backmux start`
    /// so the broker reloads its event log via `session/resume` or `session/load`.
    pub fn resume_folder_session(&mut self, session: FolderSession) -> Vec<TranscriptEntry> {
        if session.broker_id.contains(':') {
            return self.history_task(None, Some(session.broker_id), None);
        }
        if self
            .attached
            .as_ref()
            .is_some_and(|(s, _)| s.broker_id() == session.broker_id)
        {
            return vec![TranscriptEntry::Notice(
                "Already attached to this session. Use /agent list to switch agents or /resume to switch sessions.".into(),
            )];
        }
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice(
                "The Backmux store cannot be found, so no session can be resumed.".into(),
            )];
        };
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => return vec![TranscriptEntry::Notice(e)],
        };
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let mut out = Vec::new();
        if let Some(task) = self.pending.take() {
            let _ = task.cancel_and_notice();
        }
        if self.owned_broker.as_deref() != Some(session.broker_id.as_str()) {
            if let Some(note) = self.release_owned_broker() {
                out.push(TranscriptEntry::Notice(note));
            }
        }
        let mut started_by_us = false;
        if !session.running {
            if let Err(e) = restart_ended_broker(&session.broker_id, &self.cwd) {
                out.push(TranscriptEntry::Notice(format!(
                    "Cannot restart session {}: {e}",
                    session.display_title()
                )));
                return out;
            }
            started_by_us = true;
        }
        self.launch_name = None;
        if let Some(name) = session.explicit_name.clone() {
            write_terminal_title(&name);
            self.session_name = Some(name);
        } else {
            self.session_name = None;
        }
        self.owned_broker = started_by_us.then(|| session.broker_id.clone());
        let target = SessionTarget {
            broker_id: session.broker_id,
            harness: session.harness,
            machine: session.host,
            cwd: session.cwd,
            want_control: started_by_us,
            client_name: cname,
            desired_policy: self.skip_permissions.then_some(PolicyChoice::AllowAll),
        };
        out.extend(self.connect_target(&store, target));
        out
    }

    /// `/rename [name]`: renames the current session, or prints the current name.
    pub fn rename_command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let Some(broker_id) = self.attached.as_ref().map(|(s, _)| s.broker_id().to_string()) else {
            return vec![TranscriptEntry::Notice(
                "Use /resume or /agent to open a session before /rename <name>.".into(),
            )];
        };
        if args.is_empty() {
            return match self.session_name.as_deref() {
                Some(name) => vec![TranscriptEntry::Notice(format!(
                    "Current session name: {name} (usage: /rename <name>)"
                ))],
                None => vec![TranscriptEntry::Notice(
                    "Current session has no name. Usage: /rename <name>".into(),
                )],
            };
        }
        let Some(store) = self.store.as_deref() else {
            return vec![TranscriptEntry::Notice(
                "The Backmux store cannot be found, so the session cannot be renamed.".into(),
            )];
        };
        let new_name = args.join(" ");
        match rename_session(store, &broker_id, &new_name, &self.cwd) {
            Ok((clean, note)) => {
                write_terminal_title(&clean);
                self.session_name = Some(clean.clone());
                let msg = match note {
                    Some(w) => format!("Renamed session to {clean} ({w})."),
                    None => format!("Renamed session to {clean}."),
                };
                vec![TranscriptEntry::Notice(msg)]
            }
            Err(e) => vec![TranscriptEntry::Notice(format!("Cannot rename session: {e}"))],
        }
    }

    /// Applies `--model`, `--permission-mode`, and `initial_query` once the
    /// session has joined and holds control.
    pub(super) fn apply_on_join_actions(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some((session, _)) = self.attached.as_mut() else {
            return effects;
        };
        if !session.is_joined() {
            return effects;
        }
        let mut config_failed = false;
        if let Some(model) = self.launch_model.take() {
            if let Some(route) = session.route() {
                if !route.model.eq_ignore_ascii_case(&model) {
                    config_failed = true;
                    let prov = if route.offline { "Offline" } else { &route.provider };
                    effects.push(Effect::Print(vec![
                        TranscriptEntry::Notice(format!(
                            "Cannot apply --model '{model}': this session routes through {prov} ({}). Use /agent to change the provider model.",
                            route.model
                        )),
                        TranscriptEntry::Separator,
                    ]));
                }
            } else if let Some((opt, val)) = session.config_options().match_value("model", &model) {
                let req = session.set_config_option(&opt.id, &val.value);
                if !req.iter().any(|e| matches!(e, Effect::Send(_))) {
                    config_failed = true;
                }
                effects.extend(req);
            } else if session.config_options().find("model").is_some() {
                config_failed = true;
                effects.push(Effect::Print(vec![
                    TranscriptEntry::Notice(format!("Unknown model '{model}'. Use /model to list available models.")),
                    TranscriptEntry::Separator,
                ]));
            } else {
                config_failed = true;
                effects.push(Effect::Print(vec![
                    TranscriptEntry::Notice("This agent does not offer model selection.".into()),
                    TranscriptEntry::Separator,
                ]));
            }
        }
        if let Some(mode) = self.launch_permission_mode.take() {
            if let Some((opt, val)) = session.config_options().match_value("mode", &mode) {
                let req = session.set_config_option(&opt.id, &val.value);
                if !req.iter().any(|e| matches!(e, Effect::Send(_))) {
                    config_failed = true;
                }
                effects.extend(req);
            } else if session.config_options().find("mode").is_some() {
                config_failed = true;
                effects.push(Effect::Print(vec![
                    TranscriptEntry::Notice(format!("Unknown permission mode '{mode}'. Use /permissions to review access.")),
                    TranscriptEntry::Separator,
                ]));
            } else {
                config_failed = true;
                effects.push(Effect::Print(vec![
                    TranscriptEntry::Notice("This agent does not offer mode selection.".into()),
                    TranscriptEntry::Separator,
                ]));
            }
        }
        if config_failed {
            session.clear_setup_rpc_failed();
            if let Some(query) = self.initial_query.take() {
                self.restored_input = Some(query);
                effects.push(Effect::Print(vec![
                    TranscriptEntry::Notice(
                        "The requested launch configuration was rejected, so the initial query was not sent and was restored to the input."
                            .into(),
                    ),
                    TranscriptEntry::Separator,
                ]));
            }
        } else if self.initial_query.is_some() {
            if !session.controlling() {
                session.clear_setup_rpc_failed();
                if let Some(query) = self.initial_query.take() {
                    self.restored_input = Some(query);
                    effects.push(Effect::Print(vec![
                        TranscriptEntry::Notice(
                            "This pane is read-only, so the initial query was not sent and was restored to the input. Press Ctrl-T to take control, then Enter to send."
                                .into(),
                        ),
                        TranscriptEntry::Separator,
                    ]));
                }
            } else if session.take_setup_rpc_failed() {
                if let Some(query) = self.initial_query.take() {
                    self.restored_input = Some(query);
                    effects.push(Effect::Print(vec![
                        TranscriptEntry::Notice(
                            "The requested launch configuration failed, so the initial query was not sent and was restored to the input."
                                .into(),
                        ),
                        TranscriptEntry::Separator,
                    ]));
                }
            } else if !session.has_pending_setup_rpcs() {
                if let Some(query) = self.initial_query.take() {
                    effects.extend(session.prompt(&query));
                }
            }
        } else {
            session.clear_setup_rpc_failed();
        }
        effects
    }

    /// Atomically shuts down `self.owned_broker` if no other registered client
    /// is attached. Fail-safe: keeps the broker running and returns a notice if
    /// another client is attached or if the shutdown RPC cannot be confirmed.
    /// Atomically updates `<store>/console/<BACKMUX_ID>.broker` so the Backmux
    /// compositor knows which ACP broker this interface pane currently displays.
    pub(crate) fn sync_pane_broker_marker(&self) {
        let Some(store) = self.store.as_deref() else {
            return;
        };
        let Ok(pane_id) = std::env::var("BACKMUX_ID") else {
            return;
        };
        if !(12..=32).contains(&pane_id.len()) || !pane_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return;
        }
        let dir = store.join("console");
        let path = dir.join(format!("{pane_id}.broker"));
        if let Some((session, _)) = &self.attached {
            let tmp = dir.join(format!("{pane_id}.broker.tmp"));
            if std::fs::write(&tmp, format!("{}\n", session.broker_id())).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            } else {
                let _ = std::fs::remove_file(&tmp);
            }
        } else {
            let _ = std::fs::remove_file(&path);
        }
    }

    pub(crate) fn release_owned_broker(&mut self) -> Option<String> {
        let broker_id = self.owned_broker.take()?;
        let conn = if self
            .attached
            .as_ref()
            .is_some_and(|(s, _)| s.broker_id() == broker_id)
        {
            let c = self.attached.take().map(|(_, c)| c);
            self.sync_pane_broker_marker();
            c
        } else {
            None
        };
        let Some(store) = self.store.as_deref() else {
            drop(conn);
            return Some(format!(
                "Broker {broker_id} kept running (store unavailable)."
            ));
        };
        let res = request_shutdown_if_sole(store, &broker_id, conn, &self.cwd);
        match res {
            SoleShutdown::ShutDown => None,
            SoleShutdown::KeptForOthers(_) => Some(format!(
                "Broker {broker_id} kept running for another attached client."
            )),
            SoleShutdown::Failed(why) => Some(format!(
                "Broker {broker_id} kept running ({why})."
            )),
        }
    }

    /// Called when the interface exits (`/exit`, `/quit`, double `Ctrl-C`,
    /// double `Ctrl-D`, or error unwind): ends any broker this interface
    /// started unless another client is attached.
    pub fn cleanup_on_exit(&mut self) -> Option<String> {
        if let Some(task) = self.pending.take() {
            task.cancel_and_join_on_exit();
        }
        let notice = self.release_owned_broker();
        self.attached = None;
        self.sync_pane_broker_marker();
        notice
    }
}

/// RAII guard ensuring `AgentPane::cleanup_on_exit` runs even on early I/O error.
pub(crate) struct AgentExitGuard(pub(crate) AgentPane);

impl Deref for AgentExitGuard {
    type Target = AgentPane;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for AgentExitGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for AgentExitGuard {
    fn drop(&mut self) {
        if let Some(msg) = self.0.cleanup_on_exit() {
            let mut out = io::stdout();
            let _ = writeln!(out, "{msg}");
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::ui::agent_conn::Connection;
    use crate::ui::session::{Session, SessionTarget};

    pub(super) fn attached_pane(model: Option<&str>, query: Option<&str>, routed: bool) -> AgentPane {
        let mut pane = AgentPane::new(None, Path::new("/tmp"), false);
        pane.configure_launch(None, model.map(str::to_string), None, Vec::new(), query.map(str::to_string), false);
        let mut session = Session::new(SessionTarget {
            broker_id: "b1".into(), harness: "opencode".into(), machine: None,
            cwd: "/tmp".into(), want_control: true, client_name: "interface".into(), desired_policy: None,
        });
        let _ = session.start();
        let mut backmux = serde_json::Map::from_iter([
            ("role".into(), json!("controller")),
            ("sessionId".into(), json!("s1")),
            ("clientId".into(), json!(1)),
        ]);
        if routed {
            let snap = crate::bmux::gateway::monitor::Monitor::new(
                crate::bmux::gateway::Route {
                    provider: "openrouter".into(), model: "openai/gpt-4o-mini".into(),
                    credential: None, offline: false, budget: None,
                },
                Default::default(),
            ).snapshot();
            backmux.insert("gateway".into(), json!(snap));
        }
        let _ = session.handle_line(&json!({"jsonrpc": "2.0", "id": 1, "result": {"protocolVersion": 2, "_meta": {"backmux": backmux}}}).to_string());
        let _ = session.handle_line(&json!({"jsonrpc": "2.0", "id": 2, "result": {
            "sessionId": "s1", "_meta": {"backmux": backmux},
            "configOptions": [{"id": "model", "name": "Model", "category": "model", "currentValue": "sonnet",
                "options": [{"value": "sonnet", "name": "sonnet"}, {"value": "opus", "name": "opus"}]}]
        }}).to_string());
        let sock = std::env::temp_dir().join(format!("bm-unused-{}.sock", std::process::id()));
        pane.attached = Some((session, Connection::open_with_wake(sock, Duration::from_millis(5), None)));
        pane
    }

    #[test]
    fn launch_config_rejection_and_pending_rpc_gating() {
        let mut bad = attached_pane(Some("bad-model"), Some("DO NOT SEND"), false);
        let eff = bad.apply_on_join_actions();
        assert!(!eff.iter().any(|e| matches!(e, Effect::Send(m) if m["method"] == "session/prompt")));
        assert_eq!(bad.take_restored_input().as_deref(), Some("DO NOT SEND"));

        let mut fail_rpc = attached_pane(Some("opus"), Some("WAIT FOR MODEL"), false);
        let first = fail_rpc.apply_on_join_actions();
        let req_id = first.iter().find_map(|e| match e {
            Effect::Send(m) if m["method"] == "session/set_config_option" => m["id"].as_u64(), _ => None,
        }).unwrap();
        assert!(!first.iter().any(|e| matches!(e, Effect::Send(m) if m["method"] == "session/prompt")));
        assert!(fail_rpc.initial_query.is_some());
        let _ = fail_rpc.attached.as_mut().unwrap().0.handle_line(&json!({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32602, "message": "bad"}}).to_string());
        let second = fail_rpc.apply_on_join_actions();
        assert!(!second.iter().any(|e| matches!(e, Effect::Send(m) if m["method"] == "session/prompt")));
        assert_eq!(fail_rpc.take_restored_input().as_deref(), Some("WAIT FOR MODEL"));

        let mut ok_rpc = attached_pane(Some("opus"), Some("NOW SEND"), false);
        let first_ok = ok_rpc.apply_on_join_actions();
        let ok_id = first_ok.iter().find_map(|e| match e {
            Effect::Send(m) if m["method"] == "session/set_config_option" => m["id"].as_u64(), _ => None,
        }).unwrap();
        let _ = ok_rpc.attached.as_mut().unwrap().0.handle_line(&json!({"jsonrpc": "2.0", "id": ok_id, "result": {"configOptions": []}}).to_string());
        let sent_ok = ok_rpc.apply_on_join_actions();
        assert!(sent_ok.iter().any(|e| matches!(e, Effect::Send(m) if m["method"] == "session/prompt")));
        assert!(ok_rpc.initial_query.is_none());
    }
}
