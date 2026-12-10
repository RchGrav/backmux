//! The interface's attached agent: connection pumping, session state machine,
//! prompt submission, and live display panels (plan, running tool calls, text
//! still arriving, Ctrl-O detailed transcript, and permission box).
//!
//! `/agent` command routing, registry picker/install handling, and first-run
//! save-on-success live in `agent_pane_setup.rs`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;

use ratatui::text::Line;

use super::agent_conn::{ConnEvent, Connection};
use super::agent_pane_setup::PendingFirstRunSave;
use super::agent_picker::{AgentPicker, InstallPrompt};
use super::agent_tasks::{PendingTask, TaskFinished};
use super::commands::TranscriptEntry;
use super::config_picker::{ConfigPicker, PolicyChoice};
use super::diff_files::SessionDiffs;
use super::menu::CommandMenu;
use super::permission::{PermKey, PermissionBox};
use super::session::{Effect, Session};
use super::session_errors::last_broker_rpc_error;
use super::setup::UiSettings;
use super::status::{SessionState, StatusState};
use super::tool_view::working_status_line;
use super::transcript_view::TranscriptView;
use super::wakeup::WakeSender;
use crate::acp::harnesses::find_harness;
use crate::acp::install::InstallOutcome;
use crate::acp::registry::resolve_home_dir;

/// The name this pane gives the broker: "<chat name>'s interface", or
/// "interface" when the `chat-name` setting is unset.
pub(super) fn client_name(chat_name: Option<&str>) -> String {
    match chat_name.filter(|n| !n.is_empty()) {
        Some(name) => format!("{name}'s interface"),
        None => "interface".to_string(),
    }
}

/// The agent this pane is attached to, if any.
pub struct AgentPane {
    pub(crate) store: Option<PathBuf>,
    pub(crate) cwd: PathBuf,
    pub(crate) attached: Option<(Session, Connection)>,
    pub(crate) pending: Option<PendingTask>,
    pub(crate) picker: Option<AgentPicker>,
    pub(crate) install_prompt: Option<InstallPrompt>,
    pub(crate) config_picker: Option<ConfigPicker>,
    /// Interface-wide `--dangerously-skip-permissions` flag (never mutated by `/permissions`).
    pub(crate) skip_permissions: bool,
    pub(crate) deferred_prompts: VecDeque<String>,
    pub(crate) restored_input: Option<String>,
    pub(crate) pending_first_run_save: Option<PendingFirstRunSave>,
    pub(crate) pending_save_rx: Option<Receiver<TranscriptEntry>>,
    pub(crate) transcript_view: TranscriptView,
    pub(crate) wake: Option<WakeSender>,
}

impl AgentPane {
    pub fn new(store: Option<PathBuf>, cwd: &Path, skip_permissions: bool) -> Self {
        Self {
            store,
            cwd: cwd.to_path_buf(),
            attached: None,
            pending: None,
            picker: None,
            install_prompt: None,
            config_picker: None,
            skip_permissions,
            deferred_prompts: VecDeque::new(),
            restored_input: None,
            pending_first_run_save: None,
            pending_save_rx: None,
            transcript_view: TranscriptView::default(),
            wake: None,
        }
    }

    pub fn with_wake(mut self, wake: WakeSender) -> Self {
        self.wake = Some(wake);
        self
    }

    pub fn set_width(&mut self, w: u16) {
        if let Some((s, _)) = &mut self.attached {
            s.set_width(w);
        }
    }

    pub fn is_attached(&self) -> bool {
        self.attached.is_some()
    }

    pub fn picker(&self) -> Option<&AgentPicker> {
        self.picker.as_ref()
    }

    pub fn install_prompt(&self) -> Option<&InstallPrompt> {
        self.install_prompt.as_ref()
    }

    /// Returns any prompt text restored to the input box (for example, when a
    /// queued prompt could not be sent because the pane joined as a watcher or
    /// startup failed).
    pub fn take_restored_input(&mut self) -> Option<String> {
        self.restored_input.take()
    }

    /// Starts or attaches (as watcher) to `default_agent` in the background.
    /// Pressing Esc cancels startup and leaves the interface idle.
    pub fn auto_start_default(&mut self, default_agent: &str) -> Vec<TranscriptEntry> {
        let Some(store) = self.store.clone() else {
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
        self.deferred_prompts.push_back(text.to_string());
        let mut out = vec![TranscriptEntry::UserMessage(text.to_string())];
        out.extend(self.auto_start_default(default_agent));
        out.push(TranscriptEntry::Plain(String::new()));
        out
    }

    pub(super) fn clear_deferred_prompts(&mut self, reason: &str) -> Option<TranscriptEntry> {
        if self.deferred_prompts.is_empty() {
            return None;
        }
        let joined = self.deferred_prompts.drain(..).collect::<Vec<_>>().join("\n");
        self.restored_input = Some(joined);
        Some(TranscriptEntry::Notice(reason.to_string()))
    }

    /// Handles pending background tasks and what arrived on the connection.
    pub fn pump(&mut self) -> Option<Vec<TranscriptEntry>> {
        if let Some(rx) = self.pending_save_rx.take() {
            match rx.try_recv() {
                Ok(entry) => {
                    return Some(vec![entry, TranscriptEntry::Plain(String::new())]);
                }
                Err(TryRecvError::Empty) => self.pending_save_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        if let Some(task) = self.pending.take() {
            match task.poll() {
                TaskFinished::Pending(t) => self.pending = Some(t),
                TaskFinished::Disconnected(msg) => {
                    self.pending_first_run_save = None;
                    let mut out = vec![TranscriptEntry::Notice(msg.into())];
                    if let Some(note) = self.clear_deferred_prompts(
                        "Queued prompt could not be sent and was restored to the input.",
                    ) {
                        out.push(note);
                    }
                    return Some(out);
                }
                TaskFinished::Start(Ok((target, _started, registry_changed))) => {
                    let mut entries = Vec::new();
                    if registry_changed {
                        entries.push(TranscriptEntry::Notice(
                            "registry changed; /agent to review".into(),
                        ));
                    }
                    if let Some(store) = self.store.clone() {
                        entries.extend(self.connect_target(&store, target));
                    }
                    return Some(entries);
                }
                TaskFinished::Start(Err(msg)) => {
                    self.pending_first_run_save = None;
                    let mut out = vec![TranscriptEntry::Notice(msg)];
                    if let Some(note) = self.clear_deferred_prompts(
                        "Queued prompt could not be sent and was restored to the input.",
                    ) {
                        out.push(note);
                    }
                    return Some(out);
                }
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
                            v.extend(self.launch_broker(&agent_id, &[], None, false));
                            v
                        }
                        Ok(InstallOutcome::NeedsConfirm(_)) => {
                            self.pending_first_run_save = None;
                            vec![TranscriptEntry::Notice(
                                "Installation requires confirmation.".into(),
                            )]
                        }
                        Err(e) => {
                            self.pending_first_run_save = None;
                            vec![TranscriptEntry::Notice(format!("Install failed: {e}"))]
                        }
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
                    let rpc_err = (!session.is_joined() && !session.startup_error_shown())
                        .then(|| {
                            self.store
                                .as_deref()
                                .and_then(|s| last_broker_rpc_error(s, session.broker_id()))
                        })
                        .flatten();
                    match rpc_err {
                        Some((code, msg)) => effects.extend(session.closed_with_error(code, &msg)),
                        None => {
                            let detail = if session.saw_clean_exit() {
                                None
                            } else {
                                self.store.as_deref().and_then(|st| {
                                    super::agent_popups::read_broker_failure_detail(
                                        st,
                                        session.broker_id(),
                                    )
                                })
                            };
                            let msg = match detail {
                                Some(d) if !why.contains(&d) => format!("{why}: {d}"),
                                _ => why,
                            };
                            effects.extend(session.closed(&msg));
                        }
                    }
                    ended = true;
                    break;
                }
            }
        }
        let mut extra_notices = Vec::new();
        if !ended && session.is_joined() {
            if let Some(save) = self.pending_first_run_save.take() {
                let (tx, rx) = mpsc::channel();
                let wake = self.wake.clone();
                thread::spawn(move || {
                    let entry = save.commit();
                    let _ = tx.send(entry);
                    if let Some(w) = wake {
                        w.wake();
                    }
                });
                self.pending_save_rx = Some(rx);
            }
        }
        if !ended && session.is_joined() && !self.deferred_prompts.is_empty() {
            if session.controlling() {
                let queued: Vec<String> = self.deferred_prompts.drain(..).collect();
                for text in queued {
                    effects.extend(session.prompt_deferred(&text));
                }
            } else {
                let restored = self.deferred_prompts.drain(..).collect::<Vec<_>>().join("\n");
                self.restored_input = Some(restored);
                extra_notices.push(TranscriptEntry::Notice(
                    "This pane is watching, so your prompt was not sent and was restored to the input. Press Ctrl-T to take control, then Enter to send."
                        .into(),
                ));
                extra_notices.push(TranscriptEntry::Plain(String::new()));
            }
        }
        let mut out = self.apply(effects);
        out.extend(extra_notices);
        if ended {
            self.attached = None;
            self.pending_first_run_save = None;
            self.transcript_view.close();
            if let Some(note) = self.clear_deferred_prompts(
                "Connection closed before the queued prompt was sent; text restored to the input.",
            ) {
                out.push(note);
            }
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

    pub(crate) fn with_session(&mut self, act: impl FnOnce(&mut Session) -> Vec<Effect>) -> Vec<TranscriptEntry> {
        let effects = match self.attached.as_mut() {
            Some((session, _)) => act(session),
            None => {
                return vec![TranscriptEntry::Notice(
                    "No agent is attached. Run /agent to start one.".into(),
                )]
            }
        };
        self.apply(effects)
    }

    pub fn prompt(&mut self, text: &str) -> Vec<TranscriptEntry> {
        if let Some((session, _)) = &self.attached {
            if !session.is_joined() || !session.controlling() {
                self.restored_input = Some(text.to_string());
            }
        }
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
            self.pending_first_run_save = None;
            let mut out = vec![TranscriptEntry::Notice(task.cancel_and_notice().into())];
            if let Some(note) = self.clear_deferred_prompts(
                "Queued prompt cancelled and restored to the input.",
            ) {
                out.push(note);
            }
            return Some(out);
        }
        if self
            .attached
            .as_ref()
            .is_some_and(|(s, _)| s.state() == SessionState::Connecting)
        {
            self.attached = None;
            self.transcript_view.close();
            let mut out = vec![TranscriptEntry::Notice("Agent startup cancelled.".into())];
            if let Some(note) = self.clear_deferred_prompts(
                "Queued prompt cancelled and restored to the input.",
            ) {
                out.push(note);
            }
            return Some(out);
        }
        let running = self
            .attached
            .as_ref()
            .is_some_and(|(s, _)| s.is_running() && s.controlling());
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

    pub fn is_transcript_open(&self) -> bool {
        self.transcript_view.is_open()
    }

    pub fn turn_running(&self) -> bool {
        self.attached.as_ref().is_some_and(|(s, _)| s.is_turn_running())
    }

    pub fn working_line(&self, width: u16) -> Option<Line<'static>> {
        self.attached.as_ref().and_then(|(s, _)| working_status_line(s, width))
    }

    pub fn permission_key(&mut self, key: PermKey) -> Vec<TranscriptEntry> {
        self.with_session(|s| s.permission_key(key))
    }

    pub fn close_panel(&mut self) -> bool {
        self.transcript_view.close()
    }

    /// Milliseconds until the next whole-second display clock tick while a turn
    /// or permission prompt is active; `None` when idle (zero timer wakeups).
    pub fn next_clock_tick_ms(&self) -> Option<i32> {
        let session = &self.attached.as_ref()?.0;
        let elapsed = session.turn().permission_elapsed().or_else(|| session.turn_elapsed())?;
        Some(1000u128.saturating_sub(elapsed.as_millis() % 1000).clamp(1, 1000) as i32)
    }

    /// Copies the session's state into the status line and its commands into
    /// the menu.
    pub fn sync(&mut self, status: &mut StatusState, menu: &mut CommandMenu) {
        status.policy = self.active_status_policy();
        if self.pending.is_some() {
            status.session = SessionState::Connecting;
            status.sandboxed = None;
            return;
        }
        match self.attached.as_mut() {
            Some((session, _)) => {
                status.session = session.state();
                status.agent = Some(session.agent_status());
                status.sandboxed = (status.session != SessionState::Connecting)
                    .then(|| session.is_sandboxed());
                if let Some(commands) = session.take_commands() {
                    menu.set_harness_commands(commands);
                }
            }
            None if status.agent.is_some() || status.session != SessionState::IdleNoAgent => {
                status.session = SessionState::IdleNoAgent;
                status.agent = None;
                status.sandboxed = None;
                menu.set_harness_commands(Vec::new());
            }
            None => status.sandboxed = None,
        }
    }
}
