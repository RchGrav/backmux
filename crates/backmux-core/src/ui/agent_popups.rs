//! Inline picker and slash-command handlers for `AgentPane`:
//! `/model`, `/mode`, `/options`, and `/permissions`.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;

use super::agent_pane::AgentPane;
use super::agent_picker::PickerAction;
use super::agent_tasks::PendingTask;
use super::commands::TranscriptEntry;
use super::config_picker::{ConfigPicker, PickerChoice, PolicyChoice, PolicyPickerItem};
use super::session_config::ConfigOptionSummary;
use super::session_policy::status_policy;
use super::status::StatusPolicy;
use super::tool_view::agent_panel_lines;
use crate::acp::policy::{list_policy_names, load_policy, policy_file_path};
use crate::acp::registry::resolve_home_dir;

fn format_values(opt: &ConfigOptionSummary) -> String {
    opt.values
        .iter()
        .map(|v| {
            if v.name == v.value {
                v.value.clone()
            } else {
                format!("{} ({})", v.name, v.value)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl AgentPane {
    pub fn config_picker(&self) -> Option<&ConfigPicker> {
        self.config_picker.as_ref()
    }

    /// Handles a key while the `/agent` registry selector is open.
    pub fn picker_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(picker) = self.picker.as_mut() else {
            return Vec::new();
        };
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => {
                self.picker = None;
                self.pending_first_run_save = None;
                return vec![TranscriptEntry::Notice(e)];
            }
        };
        let act = picker.key(code, &home, self.store.as_deref(), self.wake.clone());
        if !matches!(act, PickerAction::Stay) {
            self.picker = None;
        }
        self.finish_picker_action(act)
    }

    /// Handles a key while the first-install confirmation prompt is open.
    pub fn install_prompt_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(prompt) = self.install_prompt.as_ref() else {
            return Vec::new();
        };
        let act = prompt.handle_key(code);
        if !matches!(act, PickerAction::Stay) {
            self.install_prompt = None;
        }
        self.finish_picker_action(act)
    }

    pub(crate) fn finish_picker_action(&mut self, act: PickerAction) -> Vec<TranscriptEntry> {
        match act {
            PickerAction::Routed(id,route) => self.launch_broker(&id,&route.command(),None,false),
            PickerAction::Resume => self.open_resume_picker(),
            PickerAction::Stay => Vec::new(),
            PickerAction::Close => {
                self.pending_first_run_save = None;
                self.clear_deferred_prompts("Queued prompt restored to the input.")
                    .into_iter()
                    .collect()
            }
            PickerAction::Notice(msg) => {
                self.source_prompt = None;
                self.pending_first_run_save = None;
                vec![TranscriptEntry::Notice(msg)]
            }
            PickerAction::Prompt(prompt) => {
                self.install_prompt = Some(*prompt);
                Vec::new()
            }
            PickerAction::InstallBackground(prompt) => {
                let home = match resolve_home_dir() {
                    Ok(h) => h,
                    Err(e) => {
                        self.pending_first_run_save = None;
                        return vec![TranscriptEntry::Notice(e)];
                    }
                };
                let agent_id = prompt.agent.id.clone();
                self.pending = Some(PendingTask::spawn_install(home, *prompt, self.wake.clone()));
                vec![TranscriptEntry::Notice(format!(
                    "Installing {agent_id}… (Esc to cancel)"
                ))]
            }
            PickerAction::Start { harness, notice } => {
                let mut out: Vec<TranscriptEntry> =
                    notice.into_iter().map(TranscriptEntry::Notice).collect();
                out.extend(self.launch_broker(&harness, &[], None, false));
                out
            }
        }
    }

    /// Active status-line policy badge: the attached session's policy when
    /// attached, else `AllowAll` when `--dangerously-skip-permissions` is active.
    pub fn active_status_policy(&self) -> Option<StatusPolicy> {
        if let Some((session, _)) = &self.attached {
            status_policy(session.policy())
        } else {
            self.skip_permissions.then_some(StatusPolicy::AllowAll)
        }
    }

    pub fn current_policy_choice(&self) -> PolicyChoice {
        if let Some((session, _)) = &self.attached {
            session.policy().clone()
        } else if self.skip_permissions {
            PolicyChoice::AllowAll
        } else {
            PolicyChoice::Ask
        }
    }

    /// Handles a key while `ConfigPicker` (`/model`, `/mode`, `/options`, `/permissions`) is open.
    pub fn config_picker_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(picker) = self.config_picker.as_mut() else {
            return Vec::new();
        };
        let choice = picker.handle_key(code);
        match choice {
            PickerChoice::Stay => Vec::new(),
            PickerChoice::Close => {
                self.config_picker = None;
                Vec::new()
            }
            PickerChoice::SetConfig {
                option_id,
                value,
                ..
            } => {
                self.config_picker = None;
                self.with_session(|s| s.set_config_option(&option_id, &value))
            }
            PickerChoice::SetPolicy(pol) => {
                self.config_picker = None;
                self.apply_policy_choice(pol)
            }
        }
    }

    /// `/model [<name|value>]` or `/mode [<name|value>]`.
    pub fn category_option_command(
        &mut self,
        category: &str,
        label: &str,
        args: &[String],
    ) -> Vec<TranscriptEntry> {
        let Some((session, _)) = &self.attached else {
            return vec![TranscriptEntry::Notice(
                "No agent is attached. Run /agent to start one.".into(),
            )];
        };
        if category == "model" && args.is_empty() {
            if let Some(route) = session.route() {
                let provider = if route.offline { "Offline" } else { &route.provider };
                return vec![TranscriptEntry::Notice(format!(
                    "Provider model · {provider} · {}\nUse /agent list to choose a provider model. /options shows the agent's own settings.",
                    route.model
                ))];
            }
        }
        let Some(opt) = session.config_options().find(category) else {
            return vec![TranscriptEntry::Notice(format!(
                "The agent offers no {label} option. Use /options to see its settings."
            ))];
        };
        if args.is_empty() {
            if opt.values.is_empty() {
                let cur = opt.current_name.unwrap_or_else(|| "unset".into());
                return vec![TranscriptEntry::Notice(format!("{}: {cur}", opt.name))];
            }
            self.config_picker = Some(ConfigPicker::for_option(opt));
            return Vec::new();
        }
        let query = args.join(" ");
        let Some((matched_opt, val)) = session.config_options().match_value(category, &query) else {
            return vec![TranscriptEntry::Notice(format!(
                "Unknown {label} '{query}'. Available: {}",
                format_values(&opt)
            ))];
        };
        self.with_session(|s| {
            s.set_config_option(&matched_opt.id, &val.value)
        })
    }

    /// `/options [<id|category> [<name|value>]]`.
    pub fn options_command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let Some((session, _)) = &self.attached else {
            return vec![TranscriptEntry::Notice(
                "No agent is attached. Run /agent to start one.".into(),
            )];
        };
        let all = session.config_options().list();
        if all.is_empty() {
            return vec![TranscriptEntry::Notice(
                "The agent offers no config options.".into(),
            )];
        }
        if args.is_empty() {
            self.config_picker = Some(ConfigPicker::all_options(all));
            return Vec::new();
        }
        let key = &args[0];
        let Some(opt) = session.config_options().find(key) else {
            let names: Vec<String> = all.iter().map(|o| o.id.clone()).collect();
            return vec![TranscriptEntry::Notice(format!(
                "Unknown option '{key}'. Available: {}",
                names.join(", ")
            ))];
        };
        if args.len() == 1 {
            if opt.values.is_empty() {
                let cur = opt.current_name.unwrap_or_else(|| "unset".into());
                return vec![TranscriptEntry::Notice(format!("{}: {cur}", opt.name))];
            }
            self.config_picker = Some(ConfigPicker::for_option(opt));
            return Vec::new();
        }
        let query = args[1..].join(" ");
        let Some((matched_opt, val)) = session.config_options().match_value(key, &query) else {
            return vec![TranscriptEntry::Notice(format!(
                "Unknown value '{query}' for {}. Available: {}",
                opt.name,
                format_values(&opt)
            ))];
        };
        self.with_session(|s| {
            s.set_config_option(&matched_opt.id, &val.value)
        })
    }

    /// `/permissions [ask|allow-all|<policy>]`.
    pub fn permissions_command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let Some((session, _)) = self.attached.as_ref() else {
            return vec![TranscriptEntry::Notice(
                "No agent is attached. Run /agent to start one.".into(),
            )];
        };
        let sandboxed = session.sandboxed;
        let home = match resolve_home_dir() {
            Ok(h) => h,
            Err(e) => return vec![TranscriptEntry::Notice(e)],
        };
        if args.is_empty() {
            let current = self.current_policy_choice();
            let items: Vec<PolicyPickerItem> = list_policy_names(&home)
                .into_iter()
                .map(|name| match load_policy(&home, &name) {
                    Ok(spec) => PolicyPickerItem {
                        builtin: !policy_file_path(&home, &name).is_ok_and(|p| p.is_file()),
                        name,
                        allows_any: spec.allows_any_tool(),
                        allows_all: spec.allows_all_tools(),
                        sandbox_off: spec.sandbox == Some(false),
                    },
                    Err(_) => PolicyPickerItem {
                        name,
                        allows_any: false,
                        allows_all: false,
                        sandbox_off: false,
                        builtin: false,
                    },
                })
                .collect();
            self.config_picker = Some(ConfigPicker::permissions(&current, sandboxed, items));
            return Vec::new();
        }
        if args.len() > 1 {
            return vec![TranscriptEntry::Notice(
                "Usage: /permissions [ask|allow-all|<policy>]".into(),
            )];
        }
        let choice = match args[0].as_str() {
            "ask" => PolicyChoice::Ask,
            "allow-all" => PolicyChoice::AllowAll,
            name => {
                if let Err(e) = load_policy(&home, name) {
                    return vec![TranscriptEntry::Notice(format!("Cannot load policy: {e}"))];
                }
                PolicyChoice::Named(name.to_string())
            }
        };
        self.apply_policy_choice(choice)
    }

    fn apply_policy_choice(&mut self, choice: PolicyChoice) -> Vec<TranscriptEntry> {
        let Some((session, _)) = self.attached.as_ref() else {
            return vec![TranscriptEntry::Notice(
                "No agent is attached. Run /agent to start one.".into(),
            )];
        };
        if !self.explicit_no_sandbox && self.owned_broker.is_some() {
            if let PolicyChoice::Named(name) = &choice {
                if let Ok(home) = resolve_home_dir() {
                    if let Ok(spec) = load_policy(&home, name) {
                        // An omitted sandbox setting only changes permission answers.
                        if spec.sandbox.is_some_and(|want| want != session.is_sandboxed()) {
                            if session.is_turn_running() {
                                self.pending_policy_restart = Some(name.clone());
                                return vec![TranscriptEntry::Notice(format!(
                                    "Switching to '{name}' (temporary for this session) when the current turn ends; press Esc to interrupt now."
                                ))];
                            }
                            return self.restart_with_policy(name);
                        }
                    }
                }
            }
        }
        self.with_session(|s| s.set_policy(&choice))
    }

    pub(crate) fn restart_with_policy(&mut self, policy: &str) -> Vec<TranscriptEntry> {
        let Some((session, _)) = self.attached.as_ref() else {
            return Vec::new();
        };
        let harness = session.harness().to_string();
        let cmd = self.last_command.clone();
        let mut out = vec![TranscriptEntry::Notice(format!(
            "Restarting {harness} under '{policy}' (temporary for this session; saved default unchanged)…"
        ))];
        self.attached = None;
        self.sync_pane_broker_marker();
        out.extend(self.launch_broker(&harness, &cmd, Some(policy), false));
        out
    }
}

/// Reads only the last 4 KiB of the broker's process log (`<store>/<id>.log` in
/// a user store, or `<store>/logs/<id>.log` in a system store) so abnormal
/// startup/disconnect failures report the real reason without reading whole logs.
pub(super) fn read_broker_failure_detail(store: &std::path::Path, broker_id: &str) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let direct = store.join(format!("{broker_id}.log"));
    let mut file = std::fs::File::open(&direct)
        .or_else(|_| std::fs::File::open(store.join("logs").join(format!("{broker_id}.log"))))
        .ok()?;
    let len = file.metadata().ok()?.len();
    let start = len.saturating_sub(4096);
    if start > 0 {
        file.seek(SeekFrom::Start(start)).ok()?;
    }
    let mut buf = Vec::with_capacity((len - start) as usize);
    file.take(4096).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            l.strip_prefix("backmux: error:")
                .or_else(|| l.strip_prefix("backmux:"))
                .unwrap_or(l)
                .trim()
        })
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    if lines.len() > 3 {
        lines = lines.split_off(lines.len() - 3);
    }
    let joined = lines.join(" | ");
    let clipped: String = joined.chars().take(512).collect();
    (!clipped.is_empty()).then_some(clipped)
}

impl AgentPane {
    /// Ctrl-O: opens or closes the full detailed transcript view.
    pub fn toggle_transcript(&mut self) -> Vec<TranscriptEntry> {
        if self.transcript_view.is_open() {
            self.transcript_view.close();
            return Vec::new();
        }
        if !self.attached.as_ref().is_some_and(|(s, _)| !s.detailed_transcript().is_empty()) {
            return vec![TranscriptEntry::Notice("No transcript details yet.".into())];
        }
        self.transcript_view.open();
        Vec::new()
    }

    /// Handles a key while the Ctrl-O detailed transcript view is open.
    pub fn transcript_key(&mut self, key: KeyEvent, width: u16, max_rows: usize) {
        let Some((session, _)) = &self.attached else {
            self.transcript_view.close();
            return;
        };
        let total = session.detailed_transcript().render_lines(usize::from(width.max(10))).len();
        self.transcript_view.handle_key(key, total, max_rows.saturating_sub(1).max(1));
    }

    /// Active permission box lines for the `Ctrl-O` overlay footer, if any.
    pub fn permission_overlay_lines(&self, width: u16) -> Vec<Line<'static>> {
        self.attached
            .as_ref()
            .and_then(|(s, _)| s.turn().permission_box())
            .map_or_else(Vec::new, |b| b.lines(width))
    }

    /// Full-screen lines for the `Ctrl-O` alternate-screen overlay.
    pub fn transcript_overlay_lines(&self, width: u16, max_rows: usize) -> Vec<Line<'static>> {
        self.attached
            .as_ref()
            .map_or_else(Vec::new, |(s, _)| {
                self.transcript_view.panel_lines(s.detailed_transcript(), width, max_rows)
            })
    }

    /// The rows above the working status line / input: running tool calls,
    /// plan, streaming text, queued prompts, and any open permission box.
    pub fn panel_lines(&self, width: u16, _max_rows: usize) -> Vec<Line<'static>> {
        self.attached
            .as_ref()
            .map_or_else(Vec::new, |(s, _)| agent_panel_lines(s, width))
    }
}
