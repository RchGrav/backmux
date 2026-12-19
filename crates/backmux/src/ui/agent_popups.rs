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
            PickerAction::Login(id, method, label) => {
                let mut entries = vec![TranscriptEntry::Notice(format!(
                    "{} · {label}. Complete sign-in with the agent.", crate::acp::harnesses::harness_label(&id)
                ))];
                entries.extend(self.launch_broker(&id, &[crate::acp::auth::LOGIN.into(), method], None));
                entries
            }
            PickerAction::Terminal(login) => {
                self.terminal_login = Some(login);
                Vec::new()
            }
            PickerAction::Key(id, var, name, token) => {
                let label=crate::acp::provider_keys::by_name(&name).map(|k|k.label.to_owned());
                let entries=self.launch_with_key(&id, &[crate::acp::auth::KEY.into(), token], None, Some((var, name)));
                if let Some((session,_))=&mut self.attached {
                    if self.owned_broker.as_deref()==Some(session.broker_id()) {session.key_provider=label}
                }
                entries
            }
            PickerAction::Routed(id, route) => self.launch_broker(&id, &route.command(), None),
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
                let display = prompt.agent.display_name().to_owned();
                self.pending = Some(PendingTask::spawn_install(home, *prompt, self.wake.clone()));
                vec![TranscriptEntry::Notice(format!(
                    "Installing {display}… (Esc to cancel)"
                ))]
            }
            PickerAction::Start { harness, notice } => {
                let mut out: Vec<TranscriptEntry> =
                    notice.into_iter().map(TranscriptEntry::Notice).collect();
                out.extend(self.launch_broker(&harness, &[], None));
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
        if category == "model" {
            if let Some(route) = session.route() {
                let provider = if route.offline { "Offline" } else { &route.provider };
                if args.is_empty() {
                    return vec![TranscriptEntry::Notice(format!(
                        "Provider model · {provider} · {}\nUse /agent list to choose a provider model. /options shows the agent's own settings.",
                        route.model
                    ))];
                }
                return vec![TranscriptEntry::Notice(format!(
                    "Cannot switch model with /model on a routed session ({provider} · {}). Run /agent to choose another provider model.",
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
        if self.attached.is_none() {
            return vec![TranscriptEntry::Notice(
                "No agent is attached. Run /agent to start one.".into(),
            )];
        }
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
                    },
                    Err(_) => PolicyPickerItem {
                        name,
                        allows_any: false,
                        allows_all: false,
                        builtin: false,
                    },
                })
                .collect();
            self.config_picker = Some(ConfigPicker::permissions(&current, items));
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
        self.with_session(|s| s.set_policy(&choice))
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

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::ui::agent_conn::Connection;
    use crate::ui::session::{Session, SessionTarget};

    #[test]
    fn model_command_with_arg_is_refused_on_routed_session() {
        let mut pane = AgentPane::new(None, Path::new("/tmp"), false);
        let mut session = Session::new(SessionTarget {
            broker_id: "b1".into(), harness: "opencode".into(), machine: None,
            cwd: "/tmp".into(), want_control: true, client_name: "interface".into(), desired_policy: None,
        });
        let _ = session.start();
        let snap = crate::bmux::gateway::monitor::Monitor::new(
            crate::bmux::gateway::Route {
                provider: "openrouter".into(), model: "openai/gpt-4o-mini".into(),
                credential: None, offline: false, budget: None,
            },
            Default::default(),
        ).snapshot();
        let meta = json!({"role":"controller","sessionId":"s1","clientId":1,"gateway":snap});
        let _ = session.handle_line(&json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"_meta":{"backmux":meta}}}).to_string());
        let _ = session.handle_line(&json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1","_meta":{"backmux":meta},"configOptions":[{"id":"model","name":"Model","category":"model","currentValue":"a","options":[{"value":"a","name":"a"}]}]}}).to_string());
        let sock = std::env::temp_dir().join(format!("bm-routed-popup-{}.sock", std::process::id()));
        pane.attached = Some((session, Connection::open_with_wake(sock, Duration::from_millis(5), None)));
        let out = pane.category_option_command("model", "model", &["other".into()]);
        assert!(out.iter().any(|e| matches!(e, TranscriptEntry::Notice(m) if m.contains("routed session"))));
    }
}

impl AgentPane {
    /// Reopen the selected agent without changing the selection in an active picker.
    pub(super) fn offer_signin(&mut self, id: &str, rejected: bool) {
        use crate::acp::registry::{detect_registry_agents, load_registry_cached_only, Platform};
        if self.picker.is_some() || self.pending.is_some() || self.store.is_none() {
            return;
        }
        let Ok(home) = resolve_home_dir() else { return };
        let registry = load_registry_cached_only(&home);
        let path = std::env::var("PATH").unwrap_or_default();
        let entries = detect_registry_agents(&registry, &path, &home, &Platform::current());
        let mut picker = super::agent_picker::AgentPicker::new(entries, None, registry.source_is_local_file);
        if picker.select_id(id) {
            picker.browser.init(self.store.as_deref(), &self.cwd);
            picker.browser.rejected = rejected;
            picker.key(KeyCode::Char('p'), &home, self.store.as_deref(), self.wake.clone());
            self.picker = Some(picker);
        }
    }
}
