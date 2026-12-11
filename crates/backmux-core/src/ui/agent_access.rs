//! The access screen's place in `AgentPane`: it opens before the default
//! agent starts, takes keys while open, and starts the agent with the chosen
//! role and folders.

use crossterm::event::KeyCode;
use ratatui::text::Line;

use super::access_picker::{load_roles, AccessAction, AccessPicker};
use super::agent_pane::AgentPane;
use super::commands::TranscriptEntry;
use crate::acp::harnesses::find_harness;
use crate::acp::registry::resolve_home_dir;

impl AgentPane {
    pub fn access_picker(&self) -> Option<&AccessPicker> {
        self.access.as_ref()
    }

    /// Lines of the open access screen, else of the open `/resume` picker.
    pub fn picker_lines(&self, width: u16) -> Option<Vec<Line<'static>>> {
        match &self.access {
            Some(a) => Some(a.render_lines(width)),
            None => self.resume_picker().map(|p| p.render_lines(width)),
        }
    }

    /// Opens the access screen for `default_agent`. Starts the agent at once
    /// when a role is already chosen, or with `--dangerously-skip-permissions`.
    pub fn start_or_ask_access(&mut self, default_agent: &str) -> Vec<TranscriptEntry> {
        self.start_or_ask_access_with(default_agent, false)
    }

    /// Opens the access screen for `agent_id`, then starts it with
    /// `/agent <agent_id>`, which installs its adapter first if needed.
    pub fn ask_access_then_agent_command(&mut self, agent_id: &str) -> Vec<TranscriptEntry> {
        self.start_or_ask_access_with(agent_id, true)
    }

    fn start_or_ask_access_with(&mut self, agent_id: &str, via_agent_command: bool) -> Vec<TranscriptEntry> {
        if self.launch_policy.is_some() || self.skip_permissions || self.store.is_none() {
            return self.start_with_access(agent_id, via_agent_command);
        }
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        let label = find_harness(agent_id).map_or(agent_id, |s| s.display_name);
        let mut picker = AccessPicker::new(agent_id, label, &self.cwd, load_roles(&home), self.add_dirs.clone());
        picker.via_agent_command = via_agent_command;
        self.access = Some(picker);
        Vec::new()
    }

    fn start_with_access(&mut self, agent_id: &str, via_agent_command: bool) -> Vec<TranscriptEntry> {
        if via_agent_command {
            self.command_inner(&[agent_id.to_string()])
        } else {
            self.auto_start_default(agent_id)
        }
    }

    /// Handles a key while the access screen is open.
    pub fn access_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(picker) = self.access.as_mut() else {
            return Vec::new();
        };
        let home = resolve_home_dir().unwrap_or_default();
        match picker.handle_key(code, &home) {
            AccessAction::Stay => Vec::new(),
            AccessAction::Cancel => {
                self.access = None;
                self.pending_first_run_save = None;
                let mut out = Vec::new();
                out.extend(self.clear_deferred_prompts("Your prompt is back in the input."));
                out.push(TranscriptEntry::Notice(
                    "No agent started. Send a prompt to choose its access again, or use /agent.".into(),
                ));
                out
            }
            AccessAction::Start { policy, folders } => {
                let agent = picker.agent_id.clone();
                let via_agent_command = picker.via_agent_command;
                self.access = None;
                self.launch_policy = Some(policy.clone());
                self.add_dirs = folders;
                let mut out = vec![TranscriptEntry::Notice(format!("Access: {policy}."))];
                out.extend(self.start_with_access(&agent, via_agent_command));
                out
            }
        }
    }
}
