//! `/agent` command routing, registry picker and install handling, broker
//! launch/attach, and first-run save-on-success for `AgentPane`.

use std::path::Path;
use std::time::Duration;

use super::agent_cmd::{
    handle_default_cmd, inspect_broker, live_brokers, plan, resolve_launch_policy_and_sandbox,
    start_broker, AgentPlan, BrokerRecord,
};
use super::agent_conn::Connection;
use super::agent_pane::{client_name, AgentPane};
use super::agent_picker::{prepare_install_action, AgentPicker, PickerAction};
use super::agent_tasks::{
    resolve_registry_command, LoadedRegistry, PendingTask, RegistryResolution,
};
use super::commands::TranscriptEntry;
use super::config_picker::PolicyChoice;
use super::setup_save::save_first_run_defaults;
use super::session::{Session, SessionTarget};
use super::session_mgr::{load_session_name, save_session_name, write_terminal_title};
use super::setup::UiSettings;
use crate::acp::registry::{resolve_home_dir, InstallMethod, RegistryAgent};
use crate::acp::sock::broker_socket_path;

/// How long the interface tries to reach a broker's socket.
const CONNECT_WAIT: Duration = Duration::from_secs(15);

/// First-run defaults held until the chosen agent actually starts.
///
/// If installation is cancelled or broker startup fails, this record is dropped
/// without writing `default-agent` or `wizard done`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFirstRunSave {
    pub default_agent: Option<String>,
    pub display_name: String,
    pub start_with_interface: bool,
}

impl PendingFirstRunSave {
    /// Persists the first-run defaults via `backmux config set` and returns
    /// the transcript notice reporting either success or the exact save error.
    pub fn commit(self) -> TranscriptEntry {
        let start_label = if self.start_with_interface {
            "start interface"
        } else {
            "start shell"
        };
        match save_first_run_defaults(
            self.default_agent.as_deref(),
            true,
            self.start_with_interface,
        ) {
            Ok(None) => TranscriptEntry::Notice(format!(
                "Saved defaults ({}, {start_label}). /wizard changes these settings.",
                self.display_name
            )),
            Ok(Some(warn)) => TranscriptEntry::Notice(format!(
                "Saved defaults ({}, {start_label}; chat name not changed: {warn}). /wizard changes these settings.",
                self.display_name
            )),
            Err(e) => TranscriptEntry::Notice(format!(
                "Started {}, but settings could not be saved: {e}",
                self.display_name
            )),
        }
    }
}

impl AgentPane {
    /// `/agent ARGS`: handles immediate commands or loads the registry on a
    /// background thread so the UI never freezes. Drops any pending first-run
    /// save so a manual `/agent` switch never saves the wrong agent as default.
    pub fn command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        self.pending_first_run_save = None;
        self.command_inner(args)
    }

    pub(super) fn command_inner(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let mut prefix = Vec::new();
        if let Some(note) = self.clear_deferred_prompts(
            "Queued prompt cleared because you ran /agent; text restored to the input.",
        ) {
            prefix.push(note);
        }
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                prefix.push(TranscriptEntry::Notice(e));
                return prefix;
            }
        };
        let settings = UiSettings::load(&home);
        if args.first().map(String::as_str) == Some("default") && !args.iter().any(|a| a == "--") {
            let value = match args.len() {
                1 => None,
                2 => Some(args[1].as_str()),
                _ => {
                    prefix.push(TranscriptEntry::Notice(super::agent_cmd::AGENT_USAGE.into()));
                    return prefix;
                }
            };
            prefix.extend(handle_default_cmd(value, &settings));
            return prefix;
        }
        if args.iter().any(|a| a == "--") {
            prefix.extend(match plan(args, &[], &[]) {
                Ok(AgentPlan::Start {
                    harness,
                    command,
                    policy,
                    no_sandbox,
                }) => self.launch_broker(&harness, &command, policy.as_deref(), no_sandbox),
                Err(msg) => vec![TranscriptEntry::Notice(msg)],
                _ => Vec::new(),
            });
            return prefix;
        }
        if args.is_empty() {
            if let Some(s) = self.store.as_deref() {
                match live_brokers(s, &self.cwd) {
                    Ok(live) => {
                        if let [rec] = live.as_slice() {
                            prefix.extend(self.attach_broker_record(rec.clone()));
                            return prefix;
                        }
                    }
                    Err(msg) => {
                        prefix.push(TranscriptEntry::Notice(msg));
                        return prefix;
                    }
                }
            }
        }
        self.pending = Some(PendingTask::spawn_registry(
            home,
            args.to_vec(),
            settings.default_agent,
            self.wake.clone(),
        ));
        prefix.push(TranscriptEntry::Notice(
            "Loading ACP agent registry… (Esc to cancel)".into(),
        ));
        prefix
    }

    pub(super) fn complete_registry_command(
        &mut self,
        args: &[String],
        loaded: LoadedRegistry,
    ) -> Vec<TranscriptEntry> {
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        if args.is_empty() {
            if let Some(s) = self.store.as_deref() {
                match live_brokers(s, &self.cwd) {
                    Ok(live) => {
                        if let [rec] = live.as_slice() {
                            return self.attach_broker_record(rec.clone());
                        }
                    }
                    Err(msg) => {
                        self.pending_first_run_save = None;
                        return vec![TranscriptEntry::Notice(msg)];
                    }
                }
            }
            self.pending_first_run_save = None;
            self.picker = Some(AgentPicker::new(
                loaded.entries,
                loaded.default_agent,
                loaded.allow_local_archive,
            ));
            return Vec::new();
        }
        match resolve_registry_command(args, loaded, &home) {
            RegistryResolution::Entries(entries) => {
                self.pending_first_run_save = None;
                entries
            }
            RegistryResolution::OpenPicker(picker) => {
                self.pending_first_run_save = None;
                self.picker = Some(picker);
                Vec::new()
            }
            RegistryResolution::PickerAction(act) => self.finish_picker_action(act),
            RegistryResolution::Launch {
                harness,
                command,
                policy,
                no_sandbox,
                notice,
            } => {
                let mut out: Vec<TranscriptEntry> =
                    notice.into_iter().map(TranscriptEntry::Notice).collect();
                out.extend(self.launch_broker(&harness, &command, policy.as_deref(), no_sandbox));
                out
            }
            RegistryResolution::Attach(target) => self.attach_broker(&target),
        }
    }

    /// Starts `agent_id` from first-run setup; saves defaults only if the
    /// broker starts cleanly.
    pub fn start_from_first_run(
        &mut self,
        agent_id: &str,
        save: PendingFirstRunSave,
    ) -> Vec<TranscriptEntry> {
        self.pending_first_run_save = Some(save);
        self.start_or_ask_access(agent_id)
    }

    /// Asks for the agent's access, then runs `/agent <agent_id>` (fetching the
    /// registry on demand); saves first-run defaults only after start.
    pub fn start_from_first_run_registry(
        &mut self,
        agent_id: &str,
        save: PendingFirstRunSave,
    ) -> Vec<TranscriptEntry> {
        self.pending_first_run_save = Some(save);
        self.ask_access_then_agent_command(agent_id)
    }

    /// Fetches or confirms installation of an adapter on first use, then
    /// launches it. Verified SHA-256 binary downloads start immediately after
    /// selection; entries without a SHA-256 digest open the confirmation box.
    pub fn install_adapter_on_first_use(
        &mut self,
        agent: &RegistryAgent,
        method: &InstallMethod,
        allow_local: bool,
        save: Option<PendingFirstRunSave>,
    ) -> Vec<TranscriptEntry> {
        self.pending_first_run_save = save;
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        match prepare_install_action(agent, method, &home, allow_local) {
            PickerAction::Prompt(prompt) if prompt.confirm.has_sha256 => {
                let name = agent.display_name().to_string();
                self.pending = Some(PendingTask::spawn_install(home, *prompt, self.wake.clone()));
                vec![TranscriptEntry::Notice(format!(
                    "Fetching ACP adapter for {name}… (Esc to cancel)"
                ))]
            }
            act => self.finish_picker_action(act),
        }
    }

    pub(crate) fn launch_broker(
        &mut self,
        harness: &str,
        command: &[String],
        explicit_policy: Option<&str>,
        no_sandbox: bool,
    ) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            self.pending_first_run_save = None;
            return vec![TranscriptEntry::Notice(
                "The Backmux store cannot be found, so no agent can start.".into(),
            )];
        };
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let mut out = Vec::new();
        if let Some(note) = self.release_owned_broker() {
            out.push(TranscriptEntry::Notice(note));
        }
        let chosen = explicit_policy.map(str::to_string).or_else(|| self.launch_policy.clone());
        let (launch_pol, sb_mode) = resolve_launch_policy_and_sandbox(chosen.as_deref(), no_sandbox);
        let (id, alias_note) = match start_broker(
            harness,
            command,
            &self.cwd,
            launch_pol.as_deref(),
            sb_mode,
            self.session_name.as_deref(),
            &self.add_dirs,
        ) {
            Ok(pair) => pair,
            Err(msg) => {
                self.pending_first_run_save = None;
                out.push(TranscriptEntry::Notice(msg));
                return out;
            }
        };
        if let Some(note) = alias_note {
            out.push(TranscriptEntry::Notice(note));
        }
        if let Some(name) = self.session_name.as_deref().filter(|s| !s.trim().is_empty()) {
            let _ = save_session_name(&store, &id, name);
        }
        self.owned_broker = Some(id.clone());
        let desired_policy = if explicit_policy.is_some() {
            None
        } else {
            self.skip_permissions.then_some(PolicyChoice::AllowAll)
        };
        let target = SessionTarget {
            broker_id: id,
            harness: harness.to_string(),
            machine: None,
            cwd: self.cwd.to_string_lossy().into_owned(),
            want_control: true,
            client_name: cname,
            desired_policy,
        };
        out.extend(self.connect_target(&store, target));
        out
    }

    pub(super) fn attach_broker(&mut self, target_name: &str) -> Vec<TranscriptEntry> {
        let rec = match inspect_broker(target_name, &self.cwd) {
            Ok(r) => r,
            Err(msg) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(msg)];
            }
        };
        self.attach_broker_record(rec)
    }

    pub(super) fn attach_broker_record(&mut self, rec: BrokerRecord) -> Vec<TranscriptEntry> {
        if self.attached.as_ref().is_some_and(|(s, _)| s.broker_id() == rec.id) {
            return vec![TranscriptEntry::Notice("Already attached to this session.".into())];
        }
        let Some(store) = self.store.clone() else {
            self.pending_first_run_save = None;
            return vec![TranscriptEntry::Notice(
                "The Backmux store cannot be found, so no agent can start.".into(),
            )];
        };
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let mut out = Vec::new();
        if self.owned_broker.as_deref() != Some(rec.id.as_str()) {
            if let Some(note) = self.release_owned_broker() {
                out.push(TranscriptEntry::Notice(note));
            }
        }
        self.owned_broker = None;
        self.session_name = load_session_name(&store, &rec.id);
        if let Some(name) = self.session_name.as_deref() {
            write_terminal_title(name);
        }
        let target = SessionTarget {
            broker_id: rec.id,
            harness: rec.harness,
            machine: rec.host,
            cwd: self.cwd.to_string_lossy().into_owned(),
            want_control: false,
            client_name: cname,
            desired_policy: self.skip_permissions.then_some(PolicyChoice::AllowAll),
        };
        out.extend(self.connect_target(&store, target));
        out
    }

    pub(super) fn connect_target(
        &mut self,
        store: &Path,
        target: SessionTarget,
    ) -> Vec<TranscriptEntry> {
        let sock = match broker_socket_path(store, &target.broker_id) {
            Ok(p) => p,
            Err(e) => return vec![TranscriptEntry::Notice(e.to_string())],
        };
        self.transcript_view.close();
        self.attached = Some((
            Session::new(target),
            Connection::open_with_wake(sock, CONNECT_WAIT, self.wake.clone()),
        ));
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::sync::Arc;

    use super::*;

    #[test]
    fn prompt_is_not_queued_behind_unrelated_registry_task() {
        let mut pane = AgentPane::new(None, Path::new("/tmp"), false);
        let (_tx, rx) = mpsc::channel();
        pane.pending = Some(PendingTask::RegistryCommand {
            args: vec![],
            rx,
            cancel: Arc::new(AtomicBool::new(false)),
        });

        let entries = pane.prompt_with_default("agy", "hello while browsing");
        assert!(
            entries.iter().any(|e| matches!(
                e,
                TranscriptEntry::Notice(m) if m.contains("Finish or cancel")
            )),
            "expected notice refusing to queue behind unrelated task: {entries:?}"
        );
        assert_eq!(pane.take_restored_input().as_deref(), Some("hello while browsing"));
        assert!(pane.deferred_prompts.is_empty());
    }

    #[test]
    fn failed_start_clears_queued_prompt_and_pending_first_run_save() {
        let mut pane = AgentPane::new(None, Path::new("/tmp"), false);
        let (tx, rx) = mpsc::channel();
        pane.pending = Some(PendingTask::Start {
            agent_id: "agy".into(),
            rx,
            cancel: Arc::new(AtomicBool::new(false)), handle: None,
        });
        pane.pending_first_run_save = Some(PendingFirstRunSave {
            default_agent: Some("antigravity-acp".into()),
            display_name: "Google Antigravity".into(),
            start_with_interface: false,
        });
        let _ = pane.prompt_with_default("agy", "do not leak me");
        assert!(!pane.deferred_prompts.is_empty());

        tx.send(Err("boom".into())).unwrap();
        let printed = pane.pump().unwrap();
        assert!(printed.iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("boom"))));
        assert!(
            printed.iter().any(|e| matches!(
                e,
                TranscriptEntry::Notice(m) if m.contains("restored to the input")
            )),
            "expected visible notice on cleared prompt: {printed:?}"
        );
        assert!(pane.deferred_prompts.is_empty());
        assert_eq!(pane.take_restored_input().as_deref(), Some("do not leak me"));
        assert!(pane.pending_first_run_save.is_none());
    }

    #[test]
    fn switching_agents_clears_queued_prompt_with_notice() {
        let mut pane = AgentPane::new(None, Path::new("/tmp"), false);
        let (_tx, rx) = mpsc::channel();
        pane.pending = Some(PendingTask::Start {
            agent_id: "agy".into(),
            rx,
            cancel: Arc::new(AtomicBool::new(false)), handle: None,
        });
        let _ = pane.prompt_with_default("agy", "old prompt");
        assert!(!pane.deferred_prompts.is_empty());

        let entries = pane.command(&["list".into()]);
        assert!(
            entries.iter().any(|e| matches!(
                e,
                TranscriptEntry::Notice(m) if m.contains("cleared")
            )),
            "expected visible notice when switching agents: {entries:?}"
        );
        assert!(pane.deferred_prompts.is_empty());
        assert_eq!(pane.take_restored_input().as_deref(), Some("old prompt"));
    }

    #[test]
    fn manual_agent_command_clears_pending_first_run_save() {
        let mut pane = AgentPane::new(None, Path::new("/tmp"), false);
        pane.pending_first_run_save = Some(PendingFirstRunSave {
            default_agent: Some("claude-acp".into()),
            display_name: "Claude Code".into(),
            start_with_interface: false,
        });
        let _ = pane.command(&["list".into()]);
        assert!(
            pane.pending_first_run_save.is_none(),
            "manual /agent command must drop pending first-run save"
        );
    }
}
