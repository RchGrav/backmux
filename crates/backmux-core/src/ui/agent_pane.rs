//! The interface's attached agent: `/agent`, the connection, the session
//! state machine, and what they show (transcript entries, the status line,
//! the harness's commands in the menu, and the live area above the input:
//! the plan, running tool calls, the text still arriving, and the
//! permission box).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::text::Line;

use super::agent_cmd::{
    handle_default_cmd, inspect_broker, live_brokers, plan, start_broker, AgentPlan, BrokerRecord,
};
use super::agent_conn::{ConnEvent, Connection};
use super::agent_picker::{prepare_install_action, AgentPicker, InstallPrompt, PickerAction};
use super::agent_tasks::{LoadedRegistry, PendingTask, TaskFinished};
use super::commands::TranscriptEntry;
use super::diff_files::SessionDiffs;
use super::menu::CommandMenu;
use super::permission::{PermKey, PermissionBox};
use super::session::{Effect, Session, SessionTarget};
use super::setup::UiSettings;
use super::status::{SessionState, StatusState};
use super::tool_view::{agent_panel_lines, working_status_line};
use super::transcript_view::TranscriptView;
use super::wakeup::WakeSender;
use crate::acp::harnesses::same_harness_or_id;
use crate::acp::install::InstallOutcome;
use crate::acp::registry::AgentAvailability;
use crate::acp::sock::broker_socket_path;

/// How long the interface tries to reach a broker's socket.
const CONNECT_WAIT: Duration = Duration::from_secs(15);

/// The name this pane gives the broker: "<chat name>'s interface", or
/// "interface" when the `chat-name` setting is unset.
fn client_name(chat_name: Option<&str>) -> String {
    match chat_name.filter(|n| !n.is_empty()) {
        Some(name) => format!("{name}'s interface"),
        None => "interface".to_string(),
    }
}

/// The agent this pane is attached to, if any.
pub struct AgentPane {
    store: Option<PathBuf>,
    cwd: PathBuf,
    attached: Option<(Session, Connection)>,
    pending: Option<PendingTask>,
    picker: Option<AgentPicker>,
    install_prompt: Option<InstallPrompt>,
    transcript_view: TranscriptView,
    wake: Option<WakeSender>,
}

impl AgentPane {
    pub fn new(store: Option<PathBuf>, cwd: &Path) -> Self {
        Self { store, cwd: cwd.to_path_buf(), attached: None, pending: None, picker: None, install_prompt: None, transcript_view: TranscriptView::default(), wake: None }
    }

    pub fn with_wake(mut self, wake: WakeSender) -> Self {
        self.wake = Some(wake);
        self
    }

    pub fn set_width(&mut self, w: u16) { if let Some((s, _)) = &mut self.attached { s.set_width(w); } }
    pub fn is_attached(&self) -> bool { self.attached.is_some() }
    pub fn picker(&self) -> Option<&AgentPicker> { self.picker.as_ref() }
    pub fn install_prompt(&self) -> Option<&InstallPrompt> { self.install_prompt.as_ref() }

    /// Starts or attaches to `default_agent` in the background on interface open.
    /// Pressing Esc cancels startup and leaves the interface idle.
    pub fn auto_start_default(&mut self, default_agent: &str) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else { return Vec::new() };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        self.pending = Some(PendingTask::spawn_start(store, home, self.cwd.clone(), default_agent.to_string(), cname, self.wake.clone()));
        vec![TranscriptEntry::Notice(format!("Starting default agent {default_agent}… (Esc to cancel)"))]
    }

    /// `/agent ARGS`: handles immediate commands or loads the registry on a
    /// background thread so the UI never freezes.
    pub fn command(&mut self, args: &[String]) -> Vec<TranscriptEntry> {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let settings = UiSettings::load(&home);
        if args.first().map(String::as_str) == Some("default") && !args.iter().any(|a| a == "--") {
            let value = match args.len() {
                1 => None,
                2 => Some(args[1].as_str()),
                _ => return vec![TranscriptEntry::Notice(super::agent_cmd::AGENT_USAGE.into())],
            };
            return handle_default_cmd(value, &settings);
        }
        if args.iter().any(|a| a == "--") {
            return match plan(args, &[], &[]) {
                Ok(AgentPlan::Start { harness, command }) => self.launch_broker(&harness, &command),
                Err(msg) => vec![TranscriptEntry::Notice(msg)],
                _ => Vec::new(),
            };
        }
        if args.is_empty() {
            let live = self.store.as_deref().map(|s| live_brokers(s, &self.cwd)).unwrap_or_default();
            if let [rec] = live.as_slice() {
                return self.attach_broker_record(rec.clone());
            }
        }
        self.pending = Some(PendingTask::spawn_registry(home, args.to_vec(), settings.default_agent, self.wake.clone()));
        vec![TranscriptEntry::Notice(
            "Loading ACP agent registry… (Esc to cancel)".into(),
        )]
    }

    fn complete_registry_command(&mut self, args: &[String], mut loaded: LoadedRegistry) -> Vec<TranscriptEntry> {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        if args.is_empty() {
            let live = self.store.as_deref().map(|s| live_brokers(s, &self.cwd)).unwrap_or_default();
            if let [rec] = live.as_slice() {
                return self.attach_broker_record(rec.clone());
            }
            self.picker = Some(AgentPicker::new(
                loaded.entries,
                loaded.default_agent,
                loaded.allow_local_archive,
            ));
            return Vec::new();
        }
        let reg_ids: Vec<String> = loaded.entries.iter().map(|e| e.agent.id.clone()).collect();
        match plan(args, &[], &reg_ids) {
            Err(msg) => vec![TranscriptEntry::Notice(msg)],
            Ok(AgentPlan::Default { value }) => {
                handle_default_cmd(value.as_deref(), &UiSettings::load(&home))
            }
            Ok(AgentPlan::Picker) => {
                self.picker = Some(AgentPicker::new(
                    loaded.entries,
                    loaded.default_agent,
                    loaded.allow_local_archive,
                ));
                Vec::new()
            }
            Ok(AgentPlan::Start { harness, command }) => {
                if command.is_empty() {
                    let pos = loaded.entries.iter().position(|e| e.agent.id.eq_ignore_ascii_case(&harness))
                        .or_else(|| loaded.entries.iter().position(|e| same_harness_or_id(&e.agent.id, &harness)));
                    if let Some(entry) = pos.map(|i| loaded.entries.swap_remove(i)) {
                        match entry.availability {
                            AgentAvailability::Available(method) => {
                                let act = prepare_install_action(&entry.agent, &method, &home, loaded.allow_local_archive);
                                return self.finish_picker_action(act);
                            }
                            AgentAvailability::Unsupported(why) => {
                                return vec![TranscriptEntry::Notice(format!(
                                    "{} cannot be installed here: {why}.",
                                    entry.agent.display_name()
                                ))];
                            }
                            AgentAvailability::Installed { registry_changed, .. } => {
                                let mut out: Vec<TranscriptEntry> = registry_changed
                                    .then(|| TranscriptEntry::Notice("registry changed; /agent to review".into()))
                                    .into_iter()
                                    .collect();
                                out.extend(self.launch_broker(&harness, &command));
                                return out;
                            }
                        }
                    }
                }
                self.launch_broker(&harness, &command)
            }
            Ok(AgentPlan::Attach { target }) => self.attach_broker(&target),
        }
    }

    /// Handles a key while the `/agent` registry selector is open.
    pub fn picker_key(&mut self, code: KeyCode) -> Vec<TranscriptEntry> {
        let Some(picker) = self.picker.as_mut() else {
            return Vec::new();
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let act = picker.handle_key(code, &home);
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

    fn finish_picker_action(&mut self, act: PickerAction) -> Vec<TranscriptEntry> {
        match act {
            PickerAction::Stay | PickerAction::Close => Vec::new(),
            PickerAction::Notice(msg) => vec![TranscriptEntry::Notice(msg)],
            PickerAction::Prompt(prompt) => {
                self.install_prompt = Some(*prompt);
                Vec::new()
            }
            PickerAction::InstallBackground(prompt) => {
                let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
                let agent_id = prompt.agent.id.clone();
                self.pending = Some(PendingTask::spawn_install(home, *prompt, self.wake.clone()));
                vec![TranscriptEntry::Notice(format!(
                    "Installing {agent_id}… (Esc to cancel)"
                ))]
            }
            PickerAction::Start { harness, notice } => {
                let mut out: Vec<TranscriptEntry> =
                    notice.into_iter().map(TranscriptEntry::Notice).collect();
                out.extend(self.launch_broker(&harness, &[]));
                out
            }
        }
    }

    fn launch_broker(&mut self, harness: &str, command: &[String]) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice("The Backmux store cannot be found, so no agent can start.".into())];
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let id = match start_broker(harness, command, &self.cwd) {
            Ok(id) => id,
            Err(msg) => return vec![TranscriptEntry::Notice(msg)],
        };
        let target = SessionTarget {
            broker_id: id,
            harness: harness.to_string(),
            machine: None,
            cwd: self.cwd_text(),
            want_control: true,
            client_name: cname,
        };
        self.connect_target(&store, target, true)
    }

    fn attach_broker(&mut self, target_name: &str) -> Vec<TranscriptEntry> {
        let rec = match inspect_broker(target_name, &self.cwd) {
            Ok(r) => r,
            Err(msg) => return vec![TranscriptEntry::Notice(msg)],
        };
        self.attach_broker_record(rec)
    }

    fn attach_broker_record(&mut self, rec: BrokerRecord) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
            return vec![TranscriptEntry::Notice("The Backmux store cannot be found, so no agent can start.".into())];
        };
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let cname = client_name(UiSettings::load(&home).chat_name.as_deref());
        let target = SessionTarget {
            broker_id: rec.id,
            harness: rec.harness,
            machine: rec.host,
            cwd: self.cwd_text(),
            want_control: false,
            client_name: cname,
        };
        self.connect_target(&store, target, false)
    }

    fn connect_target(&mut self, store: &Path, target: SessionTarget, _started: bool) -> Vec<TranscriptEntry> {
        let sock = match broker_socket_path(store, &target.broker_id) {
            Ok(p) => p,
            Err(e) => return vec![TranscriptEntry::Notice(e.to_string())],
        };
        self.transcript_view.close();
        self.attached = Some((Session::new(target), Connection::open_with_wake(sock, CONNECT_WAIT, self.wake.clone())));
        Vec::new()
    }

    fn cwd_text(&self) -> String {
        self.cwd.to_string_lossy().into_owned()
    }

    /// Handles pending background tasks and what arrived on the connection.
    pub fn pump(&mut self) -> Option<Vec<TranscriptEntry>> {
        if let Some(task) = self.pending.take() {
            match task.poll() {
                TaskFinished::Pending(t) => self.pending = Some(t),
                TaskFinished::Disconnected(msg) => return Some(vec![TranscriptEntry::Notice(msg.into())]),
                TaskFinished::Start(Ok((target, started, registry_changed))) => {
                    let mut entries = if registry_changed {
                        vec![TranscriptEntry::Notice(
                            "registry changed; /agent to review".into(),
                        )]
                    } else {
                        Vec::new()
                    };
                    if let Some(store) = self.store.clone() {
                        entries.extend(self.connect_target(&store, target, started));
                    }
                    return Some(entries);
                }
                TaskFinished::Start(Err(msg)) => return Some(vec![TranscriptEntry::Notice(msg)]),
                TaskFinished::RegistryCommand { args, loaded } => {
                    return Some(self.complete_registry_command(&args, loaded));
                }
                TaskFinished::Install { agent_id, result } => {
                    let out = match result {
                        Ok(InstallOutcome::Installed { install_dir, .. }) => {
                            let mut v = vec![TranscriptEntry::Notice(format!(
                                "Installed {agent_id} into {}.",
                                install_dir.display()
                            ))];
                            v.extend(self.launch_broker(&agent_id, &[]));
                            v
                        }
                        Ok(InstallOutcome::NeedsConfirm(_)) => {
                            vec![TranscriptEntry::Notice("Installation requires confirmation.".into())]
                        }
                        Err(e) => vec![TranscriptEntry::Notice(format!("Install failed: {e}"))],
                    };
                    return Some(out);
                }
            }
        }
        let (session, conn) = self.attached.as_mut()?;
        let events = conn.poll();
        if events.is_empty() {
            return None;
        }
        let mut effects = Vec::new();
        let mut ended = false;
        for ev in events {
            match ev {
                ConnEvent::Connected => effects.extend(session.start()),
                ConnEvent::Line(line) => effects.extend(session.handle_line(&line)),
                ConnEvent::Closed(why) => {
                    effects.extend(session.closed(&why));
                    ended = true;
                    break;
                }
            }
        }
        let out = self.apply(effects);
        if ended {
            self.attached = None;
            self.transcript_view.close();
        }
        Some(out)
    }

    fn apply(&mut self, effects: Vec<Effect>) -> Vec<TranscriptEntry> {
        let mut out = Vec::new();
        for effect in effects {
            match effect {
                Effect::Send(msg) => {
                    if let Some((_, conn)) = &self.attached {
                        conn.send(msg.to_string());
                    }
                }
                Effect::Print(entries) => out.extend(entries),
            }
        }
        out
    }

    fn with_session(&mut self, act: impl FnOnce(&mut Session) -> Vec<Effect>) -> Vec<TranscriptEntry> {
        let effects = match self.attached.as_mut() {
            Some((session, _)) => act(session),
            None => return vec![TranscriptEntry::Notice("No agent is attached. Run /agent to start one.".into())],
        };
        self.apply(effects)
    }

    pub fn prompt(&mut self, text: &str) -> Vec<TranscriptEntry> {
        self.with_session(|s| s.prompt(text))
    }

    pub fn take_control(&mut self) -> Vec<TranscriptEntry> {
        self.with_session(Session::take_control)
    }

    pub fn cycle_mode(&mut self) -> Vec<TranscriptEntry> {
        self.with_session(Session::cycle_mode)
    }

    pub fn clear_session(&mut self) -> Vec<TranscriptEntry> {
        self.transcript_view.close();
        self.with_session(Session::clear_session)
    }

    /// Esc: cancels pending background startup/registry/install or interrupts a running turn.
    pub fn cancel(&mut self) -> Option<Vec<TranscriptEntry>> {
        if let Some(task) = self.pending.take() {
            return Some(vec![TranscriptEntry::Notice(task.cancel_and_notice().into())]);
        }
        if self.attached.as_ref().is_some_and(|(s, _)| s.state() == SessionState::Connecting) {
            self.attached = None;
            self.transcript_view.close();
            return Some(vec![TranscriptEntry::Notice("Agent startup cancelled.".into())]);
        }
        let running = self.attached.as_ref().is_some_and(|(s, _)| s.is_running() && s.controlling());
        running.then(|| self.with_session(Session::cancel))
    }

    /// The files that the session changed, when an agent is attached.
    pub fn diffs(&self) -> Option<&SessionDiffs> {
        self.attached.as_ref().map(|(s, _)| s.turn().diffs())
    }

    /// True while a permission box waits for this pane's answer.
    pub fn permission_open(&self) -> bool {
        self.permission_box().is_some()
    }

    /// The open permission request box, if any.
    pub fn permission_box(&self) -> Option<&PermissionBox> {
        self.attached.as_ref().and_then(|(s, _)| s.turn().permission_box())
    }

    pub fn is_transcript_open(&self) -> bool { self.transcript_view.is_open() }
    pub fn turn_running(&self) -> bool { self.attached.as_ref().is_some_and(|(s, _)| s.is_turn_running()) }
    pub fn working_line(&self, width: u16) -> Option<Line<'static>> { self.attached.as_ref().and_then(|(s, _)| working_status_line(s, width)) }
    pub fn permission_key(&mut self, key: PermKey) -> Vec<TranscriptEntry> { self.with_session(|s| s.permission_key(key)) }
    pub fn close_panel(&mut self) -> bool { self.transcript_view.close() }

    /// Milliseconds until the next whole-second display clock tick while a turn
    /// or permission prompt is active; `None` when idle (zero timer wakeups).
    pub fn next_clock_tick_ms(&self) -> Option<i32> {
        let session = &self.attached.as_ref()?.0;
        let elapsed = session.turn().permission_elapsed().or_else(|| session.turn_elapsed())?;
        Some(1000u128.saturating_sub(elapsed.as_millis() % 1000).clamp(1, 1000) as i32)
    }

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
        let Some((session, _)) = &self.attached else { self.transcript_view.close(); return; };
        let total = session.detailed_transcript().render_lines(usize::from(width.max(10))).len();
        self.transcript_view.handle_key(key, total, max_rows.saturating_sub(1).max(1));
    }

    /// Copies the session's state into the status line and its commands into
    /// the menu.
    pub fn sync(&mut self, status: &mut StatusState, menu: &mut CommandMenu) {
        if self.pending.is_some() {
            status.session = SessionState::Connecting;
            return;
        }
        match self.attached.as_mut() {
            Some((session, _)) => {
                status.session = session.state();
                status.agent = Some(session.agent_status());
                if let Some(commands) = session.take_commands() {
                    menu.set_harness_commands(commands);
                }
            }
            None if status.agent.is_some() || status.session != SessionState::IdleNoAgent => {
                status.session = SessionState::IdleNoAgent;
                status.agent = None;
                menu.set_harness_commands(Vec::new());
            }
            None => {}
        }
    }

    /// Active permission box lines for the `Ctrl-O` overlay footer, if any.
    pub fn permission_overlay_lines(&self, width: u16) -> Vec<Line<'static>> {
        self.attached.as_ref().and_then(|(s, _)| s.turn().permission_box()).map_or_else(Vec::new, |b| b.lines(width))
    }

    /// Full-screen lines for the `Ctrl-O` alternate-screen overlay.
    pub fn transcript_overlay_lines(&self, width: u16, max_rows: usize) -> Vec<Line<'static>> {
        self.attached.as_ref().map_or_else(Vec::new, |(s, _)| self.transcript_view.panel_lines(s.detailed_transcript(), width, max_rows))
    }

    /// The rows above the working status line / input: running tool calls,
    /// plan, streaming text, queued prompts, and any open permission box.
    pub fn panel_lines(&self, width: u16, _max_rows: usize) -> Vec<Line<'static>> {
        self.attached.as_ref().map_or_else(Vec::new, |(s, _)| agent_panel_lines(s, width))
    }
}
