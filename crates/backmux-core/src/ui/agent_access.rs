//! The access screen's place in `AgentPane`: it opens before an agent starts
//! from the interface's start, first-run setup, or a first prompt, takes keys
//! while open, and then starts the agent with the chosen role and folders.

use crossterm::event::KeyCode;
use super::selection::Selection;

use super::access_picker::{load_roles, AccessAction, AccessPicker};
use super::agent_pane::AgentPane;
use super::agent_pane_setup::PendingFirstRunSave;
use super::agent_picker::{prepare_install_action, PickerAction};
use super::agent_tasks::PendingTask;
use super::commands::TranscriptEntry;
use crate::acp::harnesses::find_harness;
use crate::acp::registry::{resolve_home_dir, InstallMethod, RegistryAgent};

/// How the agent starts once the access screen has a role.
pub enum AccessThen {
    /// Start it as the default agent.
    Default,
    /// Run `/agent <id>`, which loads the registry and installs if needed.
    AgentCommand,
    /// Fetch or confirm its adapter, then start it.
    Install { agent: Box<RegistryAgent>, method: InstallMethod, allow_local: bool },
}

impl AgentPane {
    pub fn access_picker(&self) -> Option<&AccessPicker> {
        self.access.as_ref().map(|(picker, _)| picker)
    }

    pub fn target_picker(&self) -> Option<&super::target_picker::TargetPicker> {
        self.target_picker.as_ref()
    }

    pub fn open_target_picker(&mut self, cmd: &str) -> Vec<TranscriptEntry> {
        let Some(filter) = super::target_picker::target_picker_filter(cmd) else {
            return Vec::new();
        };
        let tty = super::registry::needs_terminal(cmd, &[]);
        match super::target_picker::TargetPicker::open(cmd, filter, tty) {
            Ok(p) => {
                self.target_picker = Some(p);
                Vec::new()
            }
            Err(msg) => vec![TranscriptEntry::Notice(msg)],
        }
    }

    pub fn target_picker_key(&mut self, code: KeyCode) -> super::target_picker::TargetAction {
        let Some(picker) = self.target_picker.as_mut() else {
            return super::target_picker::TargetAction::Stay;
        };
        let act = picker.handle_key(code);
        if act != super::target_picker::TargetAction::Stay {
            self.target_picker = None;
        }
        act
    }

    /// Lines of the open access screen, target picker, or `/resume` picker.
    pub(super) fn selection(&self, width: u16) -> Option<Selection> {
        if let Some((picker, _)) = &self.access {
            return Some(picker.panel(width));
        }
        if let Some(picker) = &self.target_picker {
            return Some(picker.panel(width));
        }
        self.resume_picker().map(|p| p.panel(width))
    }

    /// Opens the access screen for `default_agent`. Starts the agent at once
    /// when a role is already chosen, or with `--dangerously-skip-permissions`.
    pub fn start_or_ask_access(&mut self, default_agent: &str) -> Vec<TranscriptEntry> {
        let label = find_harness(default_agent).map_or(default_agent, |s| s.display_name).to_string();
        self.ask_access(default_agent, &label, AccessThen::Default)
    }

    /// Opens the access screen, then runs `/agent <agent_id>`.
    pub fn ask_access_then_agent_command(&mut self, agent_id: &str) -> Vec<TranscriptEntry> {
        let label = find_harness(agent_id).map_or(agent_id, |s| s.display_name).to_string();
        self.ask_access(agent_id, &label, AccessThen::AgentCommand)
    }

    /// Opens the access screen, then fetches or confirms the adapter on first
    /// use and launches it. Verified SHA-256 binary downloads start at once;
    /// entries without a SHA-256 digest open the confirmation box.
    pub fn install_adapter_on_first_use(
        &mut self,
        agent: &RegistryAgent,
        method: &InstallMethod,
        allow_local: bool,
        save: Option<PendingFirstRunSave>,
    ) -> Vec<TranscriptEntry> {
        self.pending_first_run_save = save;
        let then = AccessThen::Install {
            agent: Box::new(agent.clone()),
            method: method.clone(),
            allow_local,
        };
        self.ask_access(&agent.id, agent.display_name(), then)
    }

    fn ask_access(&mut self, agent_id: &str, label: &str, then: AccessThen) -> Vec<TranscriptEntry> {
        if self.launch_policy.is_some() || self.skip_permissions || self.store.is_none() {
            return self.start_with_access(agent_id, then);
        }
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        let roles = load_roles(&home);
        if roles.is_empty() {
            self.pending_first_run_save = None;
            let reason = super::access_picker::load_role(&home, "default").err().unwrap_or_default();
            return vec![TranscriptEntry::Notice(format!("No usable access policy. {reason}"))];
        }
        let picker = AccessPicker::new(agent_id, label, &self.cwd, roles, self.add_dirs.clone());
        self.access = Some((picker, then));
        Vec::new()
    }

    fn start_with_access(&mut self, agent_id: &str, then: AccessThen) -> Vec<TranscriptEntry> {
        match then {
            AccessThen::Default => self.auto_start_default(agent_id),
            AccessThen::AgentCommand => self.command_inner(&[agent_id.to_string()]),
            AccessThen::Install { agent, method, allow_local } => {
                self.install_adapter_now(&agent, &method, allow_local)
            }
        }
    }

    fn install_adapter_now(
        &mut self,
        agent: &RegistryAgent,
        method: &InstallMethod,
        allow_local: bool,
    ) -> Vec<TranscriptEntry> {
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        match prepare_install_action(agent, method, &home, allow_local) {
            PickerAction::Prompt(prompt) => {
                let name = agent.display_name().to_string();
                self.pending = Some(PendingTask::spawn_install(home, *prompt, self.wake.clone()));
                vec![TranscriptEntry::Notice(format!(
                    "Fetching ACP adapter for {name}… (Esc to cancel)"
                ))]
            }
            act => self.finish_picker_action(act),
        }
    }

    /// Pastes text into the access screen when adding a folder.
    pub fn access_paste(&mut self, text: &str) {
        if let Some((picker, _)) = self.access.as_mut() {
            picker.handle_paste(text);
        }
    }

    /// Handles a key while the access screen is open.
    pub fn access_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some((picker, _)) = self.access.as_mut() else {
            return Vec::new();
        };
        let home = resolve_home_dir().unwrap_or_default();
        match picker.handle_key(code, &home) {
            AccessAction::Stay => Vec::new(),
            AccessAction::Cancel => {
                self.access = None;
                // First-run defaults are saved only once the agent starts.
                let first_run = self.pending_first_run_save.take().is_some();
                let mut out = Vec::new();
                if let Some(q) = self.initial_query.take() {
                    if self.restored_input.is_none() {
                        self.restored_input = Some(q);
                    }
                }
                out.extend(self.clear_deferred_prompts("Your prompt is back in the input."));
                out.push(TranscriptEntry::Notice(if first_run {
                    "No agent started, and setup is not saved. /agent starts an agent; /wizard runs setup again.".into()
                } else {
                    "No agent started. Send a prompt to choose its access again, or use /agent.".into()
                }));
                out
            }
            AccessAction::Start {
                policy,
                folders,
                save_default,
            } => {
                let Some((picker, then)) = self.access.take() else {
                    return Vec::new();
                };
                self.launch_policy = Some(policy.clone());
                self.add_dirs = folders;
                let mut out = Vec::new();
                if save_default {
                    match super::setup::save_setting(super::setup::DEFAULT_POLICY_KEY, &policy) {
                        Ok(()) => out.push(TranscriptEntry::Notice(format!(
                            "Access: {policy} (saved as default-policy)."
                        ))),
                        Err(_) => out.push(TranscriptEntry::Notice(format!(
                            "Access: {policy} (could not save default-policy)."
                        ))),
                    }
                } else {
                    out.push(TranscriptEntry::Notice(format!("Access: {policy}.")));
                }
                out.extend(self.start_with_access(&picker.agent_id, then));
                out
            }
        }
    }
}
